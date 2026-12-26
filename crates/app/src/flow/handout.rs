//! Steps for what is handed on: pictures that become images of the study. Data:
//! `examples/make_test_data/handout.rs`.

use super::data::Size;
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::made::To;
use crate::movie::{MoviePage, ask_marked};
use crate::print::page::Report;
use crate::tasks::lock;
use eframe::egui::{self, ColorImage};
use std::sync::{Arc, Mutex};
use viewer_engine::Command as Change;
use viewer_library::StudyId;
use viewer_mpr::{Command as Move, View};
use viewer_roi_tools::Tool;
use viewer_types::Vec3;

type Begin = fn(&mut App, &mut Stage) -> Result<(), String>;
/// What the report says, as soon as it is done.
type End = fn(&mut App) -> Result<Option<String>, String>;

struct Do(&'static str, Begin, End);

impl Step for Do {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(app, stage)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let done = (self.2)(app)?.filter(|_| stage.settled(app));
        let ready = done.is_some();
        stage.note = done.or(stage.note.take());
        Ok(ready)
    }
}

/// Another width, when the tab has followed too.
struct Wide(Size);

impl Step for Wide {
    fn resizes(&self) -> bool {
        self.0.resizes()
    }

    fn name(&self) -> String {
        self.0.name()
    }

    fn slow_by_nature(&self) -> bool {
        true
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
        Ok(self.0.done(stage, app, ctx)? && stage.settled(app))
    }
}

/// The tilted slices with a measurement on the third of them, which is turned.
struct Measured;

const LENGTH: [[f64; 2]; 2] = [[8.0, 12.0], [50.0, 30.0]];

impl Step for Measured {
    fn name(&self) -> String {
        "measured".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = study(app)?;
        let view = app.open(study, None).ok_or("the study did not open")?;
        stage.view = Some(view);
        app.set_layout(view, 1, 1);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) || !app.pictures_ready() {
            return Ok(false);
        }
        let view = stage.view_mut(app)?;
        let rois = view.rois_mut();
        if rois.on_image(0).len() == 1 {
            rois.set_tool(None);
            return Ok(!rois.is_unsaved());
        }
        view.apply(Change::GoTo(2));
        let rois = view.rois_mut();
        if !rois.is_described(0) {
            rois.set_tool(Some(Tool::Select));
            return Ok(false);
        }
        rois.draw(0, Tool::Length, &LENGTH, false)?;
        view.apply(Change::SetRotation(20.0));
        Ok(false)
    }
}

fn study(app: &App) -> Result<StudyId, String> {
    let mut rows = (0..2).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.patient_id == "EX-6200");
    Ok(row.ok_or("the study is missing")?.id)
}

fn page<R>(
    app: &mut App,
    work: impl FnOnce(&mut MoviePage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.movie.pages.values_mut().last() {
        Some(page) => work(page, cx),
        None => Err("the tab is missing".into()),
    });
    done.ok_or("the library is not open")?
}

fn capture(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let command = stage.view_mut(app)?.capture(true);
    let command = command.ok_or("the viewer has no images")?;
    stage.view = None;
    stage.tab = Some(FeatureTab(Kind::Movie, 1));
    app.request(Request::To(Kind::Movie, command));
    Ok(())
}

fn marked(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let study = study(app)?;
    stage.tab = Some(FeatureTab(Kind::Movie, 2));
    app.request(ask_marked(study, None));
    Ok(())
}

fn ready(app: &mut App) -> Result<Option<String>, String> {
    page(app, |page, _| match (page.settled(), page.trouble()) {
        (false, _) => Ok(None),
        (true, Some(why)) => Err(why.into()),
        (true, None) => Ok(Some(format!("{} pictures", page.count()))),
    })
}

fn save(app: &mut App, _: &mut Stage) -> Result<(), String> {
    page(app, |page, cx| {
        page.save_in_study(cx);
        Ok(())
    })
}

fn stored(app: &mut App) -> Result<Option<String>, String> {
    page(app, |page, _| match (&page.stored, page.settled()) {
        (Some(Err(why)), _) => Err(why.clone()),
        (Some(Ok(stored)), true) if stored.missing == 0 => Ok(Some(format!("{stored:?}"))),
        (Some(Ok(stored)), true) => Err(format!("{stored:?}")),
        _ => Ok(None),
    })
}

/// The new image, as the viewer shows it.
struct New;

impl Step for New {
    fn name(&self) -> String {
        "new-image".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        let study = study(app)?;
        stage.view = Some(app.open(study, None).ok_or("the study did not open")?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) || !app.pictures_ready() {
            return Ok(false);
        }
        let id = stage.view.ok_or("no view")?;
        let rows = stage.view_mut(app)?.series_rows();
        let new = |r: &&viewer_library::SeriesRow| r.description.starts_with("Picture: ");
        let new = rows.iter().find(new).ok_or("the series is missing")?.id;
        let shown = stage.view_mut(app)?.active().map(|c| c.row.id);
        if shown == Some(new) {
            return Ok(true);
        }
        app.with_view(id, |v, s| v.show_series(0, new, s));
        Ok(false)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let content = stage.view_mut(app)?.active().ok_or("no image")?;
        let place = content.header().and_then(|h| h.geometry);
        stage.note = Some(format!("{:?}", place.ok_or("it has no place")?.origin));
        Ok(())
    }
}

/// What the clipboard has here.
static COPIED: Mutex<Option<ColorImage>> = Mutex::new(None);

/// Clipboard and windows are those of the user, so none of them is touched here.
fn stand_in(app: &mut App) {
    app.handout.copier = Arc::new(|image| {
        *lock(&COPIED) = Some(image.clone());
        Ok(())
    });
    app.handout.shower = |_| Ok(());
}

/// The image in front goes to the clipboard, with the patient's name or without.
struct Copy(bool);

impl Step for Copy {
    fn name(&self) -> String {
        match self.0 {
            true => "copied-with-name".into(),
            false => "copied".into(),
        }
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stand_in(app);
        *lock(&COPIED) = None;
        app.copy_image(stage.view.ok_or("no view")?, self.0);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let told = app.notice.clone().filter(|_| stage.settled(app));
        let Some((image, told)) = lock(&COPIED).clone().zip(told) else {
            return Ok(false);
        };
        let file = stage.dir.join(format!("clipboard-{}.png", self.name()));
        crate::prototype::save_png(&file, &image).map_err(|e| e.to_string())?;
        stage.note = Some(told);
        Ok(true)
    }
}

fn show_file(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let image = stage.view_mut(app)?.front().ok_or("no image")?.1;
    app.show_file(egui::ViewportId::ROOT, Some(image), &[]);
    Ok(())
}

fn asked(app: &mut App) -> Result<Option<String>, String> {
    Ok(app.handout.asks().then(String::new))
}

/// Presses at this place, or the Escape key.
struct Press(&'static str, Option<[f32; 2]>);

impl Step for Press {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        app.settings_mut().program.menu_bar = true;
        let modifiers = egui::Modifiers::NONE;
        if self.1.is_none() {
            let key = |pressed| egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            super::send_events(ctx, vec![key(true), key(false)]);
        }
        if let Some(at) = self.1 {
            let pos = egui::pos2(at[0], at[1]);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            };
            super::send_events(
                ctx,
                vec![egui::Event::PointerMoved(pos), button(true), button(false)],
            );
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let open = egui::Popup::is_any_open(ctx) || app.handout.asks();
        Ok(open == self.1.is_some() && stage.settled(app))
    }
}

/// The menu bar comes with the next picture.
fn with_menu_bar(app: &mut App, _: &mut Stage) -> Result<(), String> {
    app.settings_mut().program.menu_bar = true;
    Ok(())
}

fn without_menu_bar(app: &mut App, _: &mut Stage) -> Result<(), String> {
    app.settings_mut().program.menu_bar = false;
    Ok(())
}

fn now(_: &mut App) -> Result<Option<String>, String> {
    Ok(Some(String::new()))
}

/// The tilted slices as a volume, in the first window of this kind.
struct Volume(Kind);

impl Step for Volume {
    fn name(&self) -> String {
        match self.0 {
            Kind::Mpr => "mpr".into(),
            Kind::Cpr => "curved-mpr".into(),
            _ => "3d".into(),
        }
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = study(app)?;
        let library = app.library().ok_or("no library")?;
        let all = library.series(study).map_err(|e| e.to_string())?;
        let series = all.iter().find(|s| s.description == "Tilted slices");
        let series = series.ok_or("the series is missing")?.id;
        stage.view = None;
        stage.tab = Some(FeatureTab(self.0, 1));
        app.request(Request::To(self.0, Command::OpenSeries(series)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let there = app.feature_window(FeatureTab(self.0, 1)) == Some(false);
        Ok(there && stage.settled(app))
    }
}

/// In the middle of a slice, from 0.
fn middle_of(slice: f64, column: f64) -> Vec3 {
    const FIRST: Vec3 = [-30.0, -40.0, 12.0];
    const ROW: Vec3 = [0.8, 0.6, 0.0];
    const COLUMN: Vec3 = [-0.36, 0.48, 0.8];
    const NORMAL: Vec3 = [0.48, -0.64, 0.6];
    std::array::from_fn(|i| {
        FIRST[i] + ROW[i] * column + COLUMN[i] * 1.5 * 45.0 + NORMAL[i] * 4.0 * slice
    })
}

/// A length along the slices, and the plane through it.
fn measure_volume(app: &mut App, _: &mut Stage) -> Result<(), String> {
    let window = app.features.mpr.window_mut(1);
    let scene = window.and_then(|w| w.scene_mut()).ok_or("no volume")?;
    let [from, to] = [middle_of(1.0, 21.0), middle_of(5.0, 21.0)];
    scene.apply(Move::MoveCrosshair {
        to: std::array::from_fn(|i| (from[i] + to[i]) / 2.0),
    });
    // Along the rows of the slices, which are those of the plane.
    let [a, b] = [-9.0, 9.0].map(|by| middle_of(3.0, 21.0 + by));
    scene.keep_measure(View::Axial, vec![a, b]);
    scene.active = View::Axial;
    Ok(())
}

fn path(app: &mut App, _: &mut Stage) -> Result<(), String> {
    let window = app.features.cpr.window_mut(1).ok_or("no window")?;
    let bend = [0.0, 3.0, 5.0, 3.0, 0.0];
    let points = bend.iter().enumerate();
    let points: Vec<Vec3> = points
        .map(|(i, by)| middle_of(i as f64 * 1.75, 21.0 + by))
        .collect();
    match window.curve.replace(&points) {
        true => Ok(()),
        false => Err("the path was refused".into()),
    }
}

/// From the menu of the program, which prints what is in front.
pub(super) struct HandOn(pub Kind, pub To);

impl Step for HandOn {
    fn name(&self) -> String {
        let what = match self.0 {
            Kind::Mpr => "plane",
            Kind::Cpr => "curved",
            _ => "3d",
        };
        match self.1 {
            To::Paper => format!("{what}-on-paper"),
            _ => format!("{what}-for-mail"),
        }
    }

    fn slow_by_nature(&self) -> bool {
        true
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        // Not by the number of pages: one that has done its work goes when another is asked for.
        let last = match self.1 {
            To::Paper => app.features.print.last,
            _ => app.features.movie.last,
        };
        let kind = match self.1 {
            To::Paper => Kind::Print,
            _ => Kind::Movie,
        };
        stage.tab = Some(FeatureTab(kind, last + 1));
        app.request(Request::To(self.0, Command::HandOn(1, self.1)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let there = stage.tab.is_some_and(|t| app.feature_window(t).is_some());
        if !there || !stage.settled(app) {
            return Ok(false);
        }
        if self.1 == To::Paper {
            let page = app.features.print.pages.values().last().ok_or("no page")?;
            if let Some(why) = page.trouble() {
                return Err(why.into());
            }
        }
        Ok(true)
    }
}

/// The pages as a file, as nothing is ever sent to a printer here.
fn as_pdf(app: &mut App, stage: &mut Stage) -> Result<(), String> {
    let file = stage.dir.join("curved.pdf");
    let done = app.with_features(|f, cx| {
        let page = f.print.pages.values_mut().last()?;
        page.save_to(file, cx);
        Some(())
    });
    done.flatten().ok_or("no page".into())
}

fn is_written(app: &mut App) -> Result<Option<String>, String> {
    let page = app.features.print.pages.values().last().ok_or("no page")?;
    match &page.report {
        Some(report @ Report::Printed { missing: 0, .. }) => Ok(Some(format!("{report:?}"))),
        Some(report) => Err(format!("{report:?}")),
        None => Ok(None),
    }
}

fn true_size(app: &mut App, _: &mut Stage) -> Result<(), String> {
    let page = app.features.print.pages.values_mut().last();
    page.ok_or("no page")?.form.true_size = true;
    Ok(())
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let wide = |points| -> Box<dyn Step> { Box::new(Wide(Size(points))) };
    vec![
        Box::new(Measured),
        Box::new(Copy(false)),
        wide(2752.0),
        wide(1000.0),
        Box::new(Copy(true)),
        step("folder-question", show_file, asked),
        wide(1000.0),
        wide(1600.0),
        Box::new(Press("folder-not-shown", None)),
        step("menu-bar", with_menu_bar, now),
        Box::new(Press("file-menu", Some([20.0, 12.0]))),
        Box::new(Press("export-menu", Some([60.0, 230.0]))),
        Box::new(Press("file-menu-closed", None)),
        Box::new(Press("edit-menu", Some([111.0, 12.0]))),
        Box::new(Press("edit-menu-closed", None)),
        step("no-menu-bar", without_menu_bar, now),
        step("image-as-dicom", capture, ready),
        wide(2752.0),
        wide(1600.0),
        wide(1000.0),
        step("image-in-study", save, stored),
        wide(1600.0),
        step("rois-and-key-images", marked, ready),
        wide(1000.0),
        Box::new(New),
        wide(1600.0),
        Box::new(Volume(Kind::Mpr)),
        step("measured-in-the-volume", measure_volume, now),
        Box::new(HandOn(Kind::Mpr, To::Paper)),
        wide(2752.0),
        wide(1000.0),
        step("plane-in-true-size", true_size, now),
        wide(1600.0),
        Box::new(HandOn(Kind::Mpr, To::Mail)),
        wide(1000.0),
        Box::new(Volume(Kind::Cpr)),
        step("path", path, now),
        Box::new(HandOn(Kind::Cpr, To::Paper)),
        wide(1600.0),
        step("pages-as-pdf", as_pdf, is_written),
        Box::new(Volume(Kind::Volume3d)),
        Box::new(HandOn(Kind::Volume3d, To::Paper)),
        wide(1000.0),
        wide(2752.0),
        wide(1600.0),
    ]
}
