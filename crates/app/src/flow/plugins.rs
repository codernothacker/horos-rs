//! Steps for plug-ins: installing the examples, a filter with its preview and its series, an
//! ROI tool, a table, and a plug-in that never ends. Data:
//! `examples/make_test_data/plugins.rs`, and the packages in `packages` beside the pictures.

use super::base::OpenStudy;
use super::browser::Narrow;
use super::viewer::Act;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, Feature, FeatureTab, Kind, Request};
use crate::films;
use crate::plugins::{Panel, Plugins};
use eframe::egui::{self, Event, Key, Modifiers};
use std::path::PathBuf;
use std::time::Duration;
use viewer_engine::{
    CancelToken, FrameSource, Kernel, LoadedFrame, ValueChange, ValuePlace, Work as Change,
};
use viewer_library::{SeriesId, StudyId};
use viewer_plugin::Value;
use viewer_roi::{Point, Roi, Shape};
use viewer_types::Pixels;

const MANAGER: FeatureTab = FeatureTab(Kind::Plugins, 0);

/// Waits for the panel, however long it takes.
struct Work(Act);

impl Step for Work {
    fn name(&self) -> String {
        self.0.name()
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
        _: &egui::Context,
    ) -> Result<bool, String> {
        // A study behind another tab has given its images back, and is not waited for.
        let views = stage.view.is_none() || app.views_settled();
        let work = plugins(app, |p| p.settled())?;
        Ok(stage.settled(app) && views && work && app.pictures_ready())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        nothing_is_covered(stage, app)?;
        (self.0.check)(stage, app)
    }

    fn limit(&self) -> Duration {
        Duration::from_secs(300)
    }
}

/// The panel lies over no text of the images, and not over the letters of the sides.
fn nothing_is_covered(stage: &Stage, app: &mut App) -> Result<(), String> {
    let card = plugins(app, |p| p.at_work(stage.view).and_then(|p| p.card()))?;
    let (Some(card), Some(view)) = (card, stage.view(app)) else {
        return Ok(());
    };
    let covered = view.written().find(|w| {
        let both = w.1.intersect(card);
        both.width() > 1.0 && both.height() > 1.0
    });
    match covered {
        None => Ok(()),
        Some(text) => Err(format!("the panel lies over a text at {}", text.1)),
    }
}

type Begin = fn(&mut Stage, &mut App, &egui::Context) -> Result<(), String>;
type Check = fn(&mut Stage, &mut App) -> Result<(), String>;

fn act(name: &'static str, begin: Begin, check: Check) -> Box<dyn Step> {
    Box::new(Work(Act { name, begin, check }))
}

/// Sets how many points the window has, also when the screen is not so wide.
struct Zoom(f32);

impl Step for Zoom {
    fn name(&self) -> String {
        format!("zoom-{:.2}", self.0)
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        ctx.set_zoom_factor(self.0);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        stage.note = Some(format!("{:.0} points wide", app.width_in_points()));
        Ok(stage.settled(app) && app.pictures_ready())
    }
}

fn plugins<R>(app: &mut App, work: impl FnOnce(&mut Plugins) -> R) -> Result<R, String> {
    let done = app.with_features(|f, _| work(&mut f.plugins));
    done.ok_or_else(|| "the library is not open".into())
}

fn panel<R>(
    stage: &Stage,
    app: &mut App,
    work: impl FnOnce(&mut Panel) -> Result<R, String>,
) -> Result<R, String> {
    let view = stage.view;
    plugins(app, |p| match p.at_work(view) {
        Some(panel) => work(panel),
        None => Err("there is no panel".into()),
    })?
}

fn package(stage: &Stage, name: &str) -> PathBuf {
    let beside = stage.dir.parent().unwrap_or(&stage.dir);
    beside.join("packages").join(format!("{name}.vplug"))
}

fn choose(stage: &Stage, app: &mut App, name: &str) -> Result<(), String> {
    let path = package(stage, name);
    plugins(app, |p| p.choose(path))
}

fn installed(app: &mut App, count: usize) -> Result<(), String> {
    match plugins(app, |p| p.installed().len())? {
        n if n == count => Ok(()),
        n => Err(format!("{n} plug-ins are installed, not {count}")),
    }
}

fn agree(app: &mut App) -> Result<(), String> {
    plugins(app, |p| p.agree(false))
}

fn study(app: &App) -> Result<StudyId, String> {
    Ok(app.browser.row(0).ok_or("the study is missing")?.id)
}

/// Shows the panel of an installed plug-in, by the start of its name.
fn run(stage: &Stage, app: &mut App, name: &str) -> Result<(), String> {
    let hash = plugins(app, |p| {
        let found = p
            .installed()
            .iter()
            .find(|i| i.entry.title.starts_with(name));
        found.map(|i| i.entry.hash.clone())
    })?;
    let command = Command::RunPlugin {
        hash: hash.ok_or("the plug-in is not installed")?,
        study: study(app)?,
        view: stage.view,
    };
    app.request(Request::To(Kind::Plugins, command));
    Ok(())
}

fn go(stage: &Stage, app: &mut App) -> Result<(), String> {
    panel(stage, app, |p| {
        p.begin();
        Ok(())
    })
}

fn values(frame: &LoadedFrame) -> Result<&[f32], String> {
    match &frame.frame.pixels {
        Pixels::Gray(values) => Ok(values),
        Pixels::Rgba8(_) => Err("the image is in colour".into()),
    }
}

/// Counts the values that are smaller, instead of comparing pairs as the plug-in does.
fn median(values: &[f32], width: usize, x: usize, y: usize) -> f32 {
    let height = values.len() / width;
    let near = |v: usize, d: usize, most: usize| (v + d).saturating_sub(1).min(most - 1);
    let mut all = Vec::with_capacity(9);
    for dy in 0..3 {
        for dx in 0..3 {
            all.push(values[near(y, dy, height) * width + near(x, dx, width)]);
        }
    }
    let middle = |v: &&f32| {
        let below = all.iter().filter(|w| *w < *v).count();
        let same = all.iter().filter(|w| *w == *v).count();
        below <= 4 && below + same > 4
    };
    all.iter().find(middle).copied().unwrap_or(f32::NAN)
}

fn is_median(before: &[f32], after: &[f32], width: usize) -> Result<(), String> {
    if before.len() != after.len() {
        return Err("the image has another size".into());
    }
    let wrong = (0..before.len()).find(|n| {
        let expected = median(before, width, n % width, n / width);
        (after[*n] - expected).abs() > 1e-3
    });
    match wrong {
        None => Ok(()),
        Some(n) => Err(format!("the median at pixel {n} is wrong")),
    }
}

/// An image of a series as its file has it.
fn stored(app: &mut App, series: SeriesId, image: usize) -> Result<(LoadedFrame, usize), String> {
    let entries = app.with_features(|_, cx| cx.services.library.frame_entries(series));
    let entries = entries.ok_or("the library is not open")?;
    let entries = entries.map_err(|e| e.to_string())?;
    let entry = entries.get(image).ok_or("the image is missing")?;
    let frame = films::source().decode(&entry.source, &CancelToken::default());
    let frame = frame.map_err(|e| e.to_string())?;
    Ok((frame, entries.len()))
}

fn preview_is_right(stage: &mut Stage, app: &mut App) -> Result<(), String> {
    let view = stage.view(app).ok_or("no open study")?;
    if !view.shows_preview() {
        return Err("the preview is not on the image".into());
    }
    let subject = view.subject().and_then(|s| s.frame);
    let before = subject.ok_or("there is no original image")?;
    let content = view.active().ok_or("no open series")?;
    let (_, after) = content.shown().ok_or("no image")?;
    let width = before.frame.width as usize;
    is_median(values(&before)?, values(after)?, width)
}

fn new_series(stage: &Stage, app: &mut App) -> Result<SeriesId, String> {
    panel(stage, app, |p| match (p.new_series(), p.error()) {
        (Some(series), _) => Ok(series),
        (None, Some(e)) => Err(e.to_owned()),
        (None, None) => Err("there is no new series".into()),
    })
}

/// The values of image 20 of the new series, and that the original is as it was.
fn series_is_right(stage: &mut Stage, app: &mut App) -> Result<(), String> {
    let new = new_series(stage, app)?;
    let view = stage.view(app).ok_or("no open study")?;
    let old = view.active().ok_or("no open series")?.row.id;
    let (before, count) = stored(app, old, 19)?;
    let (after, new_count) = stored(app, new, 19)?;
    if count != new_count {
        return Err(format!("{new_count} images instead of {count}"));
    }
    let width = before.frame.width as usize;
    is_median(values(&before)?, values(&after)?, width)?;
    stage.note = Some(format!("{new_count} images, one compared with its median"));
    Ok(())
}

fn close_panel(stage: &Stage, app: &mut App) -> Result<(), String> {
    panel(stage, app, |p| {
        p.end();
        Ok(())
    })
}

fn set_filter(stage: &Stage, app: &mut App, on: bool) -> Result<(), String> {
    let content = stage.view_mut(app)?.active_mut();
    let kernel = Kernel {
        name: "Edges".into(),
        size: 3,
        normalization: 1,
        matrix: vec![0, -1, 0, -1, 5, -1, 0, -1, 0],
    };
    let content = content.ok_or("no open series")?;
    content.set_filter(on.then_some(kernel), false);
    Ok(())
}

/// The first image gets 100 where it has more than 400, or what its file has. As the panel
/// "Set Pixel Values to" does it, which has its own steps in the part `measure`.
fn change_values(stage: &Stage, app: &mut App, on: bool) -> Result<(), String> {
    let place = stage.view(app).and_then(|v| v.subject());
    let source = place.ok_or("no image")?.place.source;
    let header = films::source().header(&source).map_err(|e| e.to_string())?;
    let uid = header.file.instance_uid.clone().ok_or("no UID")?;
    let change = ValueChange {
        place: ValuePlace::Everywhere,
        work: Change::Set {
            value: 100.0,
            limits: [Some(400.0), None],
        },
    };
    let changes = if on { vec![change] } else { Vec::new() };
    let done = app.with_features(|_, cx| {
        let book = crate::roi::Book::open(cx.services.library.root());
        book.set_values(vec![((uid, source.frame), changes.into())]);
        cx.services.loader.reload(&[source]);
    });
    done.ok_or_else(|| "the library is not open".into())
}

/// A module whose only function is `loop { }`, in the binary format of WebAssembly.
const ENDLESS: &[u8] = &[
    0, b'a', b's', b'm', 1, 0, 0, 0, // The version.
    1, 4, 1, 0x60, 0, 0, // One type of function, without parameters and results.
    3, 2, 1, 0, // One function.
    5, 3, 1, 0, 1, // One page of memory.
    7, 16, 2, 6, b'm', b'e', b'm', b'o', b'r', b'y', 2, 0, 3, b'r', b'u', b'n', 0, 0, 10, 9, 1, 7,
    0, 3, 0x40, 12, 0, 11, 11, // loop, branch to its start, two ends.
];

const ENDLESS_MANIFEST: &str = r#"{"interface":1,"id":"example.endless","name":"Endless",
    "version":"0.1","author":"Test of this program","description":"Never comes to an end.",
    "kind":"other","works_on":"image","gives":["message"],"seconds":3}"#;

fn key(key: Key, modifiers: Modifiers) -> [Event; 2] {
    [true, false].map(|pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    })
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let fine: Check = |_, _| Ok(());
    let nothing: Begin = |_, _, _| Ok(());
    vec![
        act(
            "manager-empty",
            |stage, app, _| {
                stage.tab = Some(MANAGER);
                app.request(Request::To(Kind::Plugins, Command::Open));
                Ok(())
            },
            |_, app| installed(app, 0),
        ),
        act(
            "before-installing",
            |stage, app, _| choose(stage, app, "median-filter"),
            |_, app| installed(app, 0),
        ),
        act(
            "installed",
            |_, app, _| agree(app),
            |_, app| installed(app, 1),
        ),
        act(
            "a-file-that-is-no-plug-in",
            |stage, app, _| {
                let path = stage.dir.join("flow.txt");
                plugins(app, |p| p.choose(path))
            },
            |_, app| installed(app, 1),
        ),
        act(
            "second",
            |stage, app, _| {
                choose(stage, app, "roi-threshold")?;
                agree(app)
            },
            |_, app| installed(app, 2),
        ),
        act(
            "third",
            |stage, app, _| {
                choose(stage, app, "series-table")?;
                agree(app)
            },
            |_, app| installed(app, 3),
        ),
        Box::new(Narrow(1000.0)),
        Box::new(OpenStudy {
            place: 0,
            layout: Some((1, 1)),
            name: "study".into(),
        }),
        act(
            "preview",
            |stage, app, _| run(stage, app, "Median"),
            preview_is_right,
        ),
        Box::new(Narrow(1600.0)),
        act("preview-1600", nothing, preview_is_right),
        Box::new(Zoom(1590.0 / 2752.0)),
        act("preview-2752", nothing, preview_is_right),
        Box::new(Zoom(1.0)),
        act(
            "preview-instead-of-a-filter",
            |stage, app, _| set_filter(stage, app, true),
            |stage, app| {
                preview_is_right(stage, app)?;
                let view = stage.view(app).ok_or("no open study")?;
                let old = view.active().ok_or("no open series")?;
                let (series, place) = (old.row.id, old.viewport.state().frame);
                let subject = view.subject().and_then(|s| s.frame);
                let subject = subject.ok_or("there is no original image")?;
                let (file, _) = stored(app, series, place)?;
                let same = values(&file)? == values(&subject)?;
                same.then_some(())
                    .ok_or("the plug-in did not get the image before the filter".into())
            },
        ),
        act(
            "the-filter-again",
            |stage, app, _| close_panel(stage, app),
            |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                let shown = view.active().and_then(|c| c.shown());
                let (_, shown) = shown.ok_or("no image")?;
                (!view.shows_preview() && shown.before.is_some())
                    .then_some(())
                    .ok_or("the filtered image is not back".into())
            },
        ),
        act(
            "without-filter",
            |stage, app, _| {
                set_filter(stage, app, false)?;
                run(stage, app, "Median")
            },
            preview_is_right,
        ),
        act(
            "radius-3",
            |stage, app, _| {
                panel(stage, app, |p| {
                    p.set("radius", Value::Number(3.0));
                    Ok(())
                })
            },
            |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                view.shows_preview()
                    .then_some(())
                    .ok_or("no preview".into())
            },
        ),
        act(
            "series-made",
            |stage, app, _| {
                panel(stage, app, |p| {
                    p.set("radius", Value::Number(1.0));
                    Ok(())
                })?;
                go(stage, app)
            },
            |stage, app| {
                preview_is_right(stage, app)?;
                series_is_right(stage, app)
            },
        ),
        act(
            "new-series",
            |stage, app, _| {
                let series = new_series(stage, app)?;
                close_panel(stage, app)?;
                let study = study(app)?;
                app.request(Request::OpenStudy(study, Some(series)));
                Ok(())
            },
            |stage, app| {
                let view = stage.view(app).ok_or("no open study")?;
                let shown = view.active().ok_or("no open series")?;
                match shown.row.description.contains("not for diagnostic use") {
                    true => Ok(()),
                    false => Err("the new series is not shown, or not marked".into()),
                }
            },
        ),
        act(
            "roi",
            |stage, app, _| {
                let study = study(app)?;
                let view = stage.view(app).ok_or("no open study")?;
                let first = view.series_rows().first().ok_or("no series")?.id;
                app.request(Request::OpenStudy(study, Some(first)));
                Ok(())
            },
            |stage, app| {
                let view = stage.view_mut(app)?;
                let place = view.subject().ok_or("no image")?.place;
                let oval = Shape::Oval {
                    center: Point { x: 260.0, y: 240.0 },
                    rx: 90.0,
                    ry: 60.0,
                };
                let rois = vec![(place.clone(), Roi::new(oval))];
                view.rois_mut().add_from_plugin(rois, &place)
            },
        ),
        act(
            "threshold-panel",
            |stage, app, _| run(stage, app, "Threshold"),
            fine,
        ),
        act(
            "threshold",
            |stage, app, _| go(stage, app),
            |stage, app| {
                let rows = panel(stage, app, |p| match (p.table(), p.error()) {
                    (Some(table), _) => Ok(table.rows.len()),
                    (None, e) => Err(e.unwrap_or("there is no table").to_owned()),
                })?;
                let view = stage.view(app).ok_or("no open study")?;
                let rois = view.rois().on_image(0);
                let brush = |r: &&std::sync::Arc<Roi>| matches!(r.shape, Shape::Brush(_));
                match rois.iter().find(brush) {
                    Some(brush) if rois.len() == 2 && brush.name.contains("Threshold") => {
                        stage.note = Some(format!("{rows} rows"));
                        Ok(())
                    }
                    _ => Err(format!("{} ROIs, or no brush with its name", rois.len())),
                }
            },
        ),
        Box::new(Narrow(1000.0)),
        act("threshold-1000", nothing, |_, _| Ok(())),
        Box::new(Narrow(1600.0)),
        act(
            "values-by-hand",
            |stage, app, _| {
                change_values(stage, app, true)?;
                go(stage, app)
            },
            |stage, app| {
                let note = panel(stage, app, |p| {
                    p.note().map(str::to_owned).ok_or("no note".into())
                })?;
                stage.note = Some(note);
                Ok(())
            },
        ),
        act(
            "values-of-the-file",
            |stage, app, _| {
                change_values(stage, app, false)?;
                go(stage, app)
            },
            |stage, app| {
                let noted = panel(stage, app, |p| Ok(p.note().is_some()))?;
                match noted {
                    true => Err("the note is still there".into()),
                    false => Ok(()),
                }
            },
        ),
        act(
            "endless",
            |stage, app, _| {
                let made = viewer_plugin::pack(ENDLESS_MANIFEST.as_bytes(), ENDLESS, None, None);
                let path = stage.dir.join("endless.vplug");
                let made = made.map_err(|e| e.to_string())?;
                std::fs::write(&path, made).map_err(|e| e.to_string())?;
                plugins(app, |p| p.choose(path))?;
                agree(app)
            },
            |_, app| installed(app, 4),
        ),
        // A panel that was just opened does not run anything yet.
        act(
            "endless-opened",
            |stage, app, _| run(stage, app, "Endless"),
            |_, _| Ok(()),
        ),
        act(
            "endless-runs",
            |stage, app, _| go(stage, app),
            |stage, app| {
                panel(stage, app, |p| match p.error() {
                    Some(e) if e.contains("longer than 3 s") => Ok(()),
                    e => Err(format!("not ended by its limit: {e:?}")),
                })
            },
        ),
        act(
            "search",
            |_, _, ctx| {
                let events = key(Key::K, Modifiers::CTRL | Modifiers::COMMAND);
                super::send_events(ctx, events.to_vec());
                Ok(())
            },
            |_, app| app.searches().then_some(()).ok_or("no search".into()),
        ),
        act(
            "search-median",
            |_, _, ctx| {
                super::send_events(ctx, vec![Event::Text("median".into())]);
                Ok(())
            },
            |_, app| app.searches().then_some(()).ok_or("no search".into()),
        ),
        act(
            "table-of-the-study",
            |stage, app, ctx| {
                super::send_events(ctx, key(Key::Escape, Modifiers::NONE).to_vec());
                close_panel(stage, app)?;
                stage.view = None;
                run(stage, app, "Table")
            },
            fine,
        ),
        act(
            "table-made",
            |stage, app, _| go(stage, app),
            |stage, app| {
                // The two series, that of the filter, and that with the ROIs is none.
                let rows = panel(stage, app, |p| match (p.table(), p.error()) {
                    (Some(table), _) => Ok(table.rows.len()),
                    (None, e) => Err(e.unwrap_or("there is no table").to_owned()),
                })?;
                (rows == 3).then_some(()).ok_or(format!("{rows} rows"))
            },
        ),
        act(
            "manager",
            |_, app, _| {
                app.request(Request::To(Kind::Plugins, Command::Open));
                Ok(())
            },
            |_, app| {
                let noted = plugins(app, |p| {
                    let mut all = p.installed().iter();
                    all.any(|i| i.entry.error.is_some())
                })?;
                noted
                    .then_some(())
                    .ok_or("the failed run is not noted".into())
            },
        ),
        Box::new(Narrow(1000.0)),
    ]
}
