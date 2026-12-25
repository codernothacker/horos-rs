//! The steps that every version of the program has to pass: import, list, open, scroll,
//! window, layouts, own windows, and every image against the reference.

use super::handover::SecondStart;
use super::{IMPORT_LIMIT, Picture, PixelCheck, Stage, Step};
use crate::app::App;
use crate::browser::View;
use crate::feature::{FeatureTab, Request};
use crate::timing::Action;
use crate::viewer::{Expected, StudyView};
use eframe::egui::{self, ViewportCommand, ViewportId, pos2, vec2};
use std::time::Duration;
use viewer_engine::{Command, Zoom};
use viewer_library::{StudyId, StudySort};

const ROUNDS: u32 = 10;
/// Studies that are opened one after the other.
const STUDIES: u32 = 8;
/// Difference between a captured pixel and the reference, of 255.
pub const PIXEL_TOLERANCE: u8 = 1;

type Steps = Vec<Box<dyn Step>>;

/// Every part begins with these. `restarted` leaves the window as the program shows it.
pub fn start(import: bool, restarted: bool) -> Steps {
    let mut steps: Steps = vec![Box::new(OpenLibrary {
        resize: !restarted,
        passes: 0,
    })];
    if import {
        steps.push(Box::new(Import));
    }
    if !restarted {
        steps.push(Box::new(List));
    }
    steps
}

pub fn steps() -> Steps {
    let mut steps: Steps = vec![
        Box::new(Search),
        Box::new(ClearSearch),
        Box::new(OpenStudy {
            place: 0,
            layout: None,
            name: "open".into(),
        }),
        Box::new(MIDDLE),
        Box::new(LAST),
        Box::new(FIRST),
        Box::new(Walk),
        Box::new(MIDDLE),
        Box::new(Change::window()),
        Box::new(Change::turn()),
        Box::new(Change::reset()),
        Box::new(Change::zoom()),
        Box::new(Change::reset()),
        Box::new(Layout(1, 2)),
        Box::new(Layout(2, 2)),
    ];
    for round in 1..=ROUNDS {
        steps.push(Box::new(TearOff(round)));
        steps.push(Box::new(Dock(round)));
    }
    steps.push(Box::new(Minimise));
    steps.push(Box::new(Restore));
    steps.push(Box::new(Maximise(true)));
    steps.push(Box::new(Maximise(false)));
    // The own window goes on while the main one is away.
    steps.push(Box::new(TearOff(ROUNDS + 1)));
    #[cfg(windows)]
    steps.push(Box::new(SettingsChange::default()));
    steps.push(Box::new(Minimise));
    steps.push(Box::new(Restore));
    steps.push(Box::new(Dock(ROUNDS + 1)));
    // Another start brings the window back.
    steps.push(Box::new(Minimise));
    steps.push(Box::new(SecondStart::default()));
    steps.push(Box::new(CloseStudy { then_all: true }));
    steps
}

/// Room for windows on this screen, in points.
fn room(ctx: &egui::Context) -> egui::Vec2 {
    let screen = ctx.input(|i| i.viewport().monitor_size);
    let screen = screen.unwrap_or(vec2(1024.0, 768.0));
    vec2(screen.x.clamp(800.0, 1400.0), screen.y.clamp(600.0, 900.0)) - vec2(24.0, 100.0)
}

fn main_size(ctx: &egui::Context, size: egui::Vec2) {
    to_main(ctx, ViewportCommand::OuterPosition(pos2(0.0, 0.0)));
    to_main(ctx, ViewportCommand::InnerSize(size));
}

fn to_main(ctx: &egui::Context, command: ViewportCommand) {
    ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
}

/// Also looks whether the window is where all of it can be seen, before it gets the size for
/// the pictures.
struct OpenLibrary {
    resize: bool,
    passes: u32,
}

impl Step for OpenLibrary {
    fn name(&self) -> String {
        "library".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        // The part "home" is about the other one.
        app.settings_mut().browser.view = View::Table;
        self.passes = 0;
        ctx.request_repaint();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        // Again, because the settings of the library are read after the start and replace it.
        app.settings_mut().browser.view = View::Table;
        self.passes += 1;
        // It is shown after its first frame.
        if self.passes == 5 {
            crate::desktop::check_places()?;
            if self.resize {
                main_size(ctx, room(ctx));
            }
        }
        Ok(self.passes > 5 && app.library_open() && app.browser.settled())
    }
}

/// Started by the application from the command line.
struct Import;

impl Step for Import {
    fn name(&self) -> String {
        "import".into()
    }

    fn limit(&self) -> Duration {
        IMPORT_LIMIT
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let Some(report) = &app.report else {
            return Ok(false);
        };
        let s = &report.summary;
        if let Some(reason) = &s.stopped {
            return Err(format!("the import stopped: {reason:?}"));
        }
        stage.imported = Some([s.imported + s.duplicates, s.failed, s.not_dicom]);
        Ok(app.browser.settled())
    }
}

struct List;

impl Step for List {
    fn name(&self) -> String {
        "list".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.report = None;
        app.browser.refresh();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if !app.browser.settled() {
            return Ok(false);
        }
        let study = app.browser.row(0).ok_or("the library is empty")?.id;
        app.browser.select(0, study);
        Ok(app.browser.preview().is_some_and(|p| !p.is_empty()) && app.pictures_ready())
    }
}

struct Search;

impl Step for Search {
    fn name(&self) -> String {
        "search".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let row = app.browser.row(0).ok_or("the library is empty")?;
        let text = [&row.patient_id, &row.patient_name, &row.description]
            .into_iter()
            .find(|t| !t.is_empty())
            .cloned();
        app.browser.search(&text.unwrap_or_default());
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if app.browser.settled() && app.browser.total() == Some(0) {
            return Err("the search does not find a study that is there".into());
        }
        Ok(app.browser.settled())
    }
}

/// And puts the study with the most images first.
struct ClearSearch;

impl Step for ClearSearch {
    fn name(&self) -> String {
        "clear-search".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.browser.search("");
        if !app.browser.sorted_by(StudySort::ImageCount) {
            app.browser.sort(StudySort::ImageCount);
        }
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(app.browser.settled())
    }
}

/// The study at a place in the list.
pub struct OpenStudy {
    pub place: u32,
    pub layout: Option<(u32, u32)>,
    pub name: String,
}

impl Step for OpenStudy {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let row = app.browser.row(self.place).ok_or("no such study")?;
        let study: StudyId = row.id;
        app.browser.select(self.place, study);
        let view = app.open(study, None).ok_or("the study did not open")?;
        stage.view = Some(view);
        if let Some((rows, columns)) = self.layout {
            app.set_layout(view, rows, columns);
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && app.pictures_ready())
    }
}

type Ask = fn(&App) -> Result<Request, String>;

/// Asks for something that opens a tab of a feature, and stays with that tab.
pub struct ShowTab {
    name: &'static str,
    tab: FeatureTab,
    ask: Ask,
}

impl ShowTab {
    pub fn new(name: &'static str, tab: FeatureTab, ask: Ask) -> Self {
        Self { name, tab, ask }
    }
}

impl Step for ShowTab {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = Some(self.tab);
        app.request((self.ask)(app)?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(app.feature_window(self.tab) == Some(false) && stage.settled(app))
    }
}

struct GoTo(&'static str, fn(usize) -> usize);

const FIRST: GoTo = GoTo("first-image", |_| 0);
const MIDDLE: GoTo = GoTo("middle-image", |count| count / 2);
const LAST: GoTo = GoTo("last-image", |count| count.saturating_sub(1));

impl Step for GoTo {
    fn name(&self) -> String {
        self.0.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let place = (self.1)(stage.images(app));
        stage.view_mut(app)?.apply(Command::GoTo(place));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }
}

/// One image after the other to the end.
struct Walk;

impl Step for Walk {
    fn name(&self) -> String {
        "all-images".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn counts_inputs(&self) -> bool {
        true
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
        let count = stage.images(app);
        let at = stage.state(app).map_or(0, |s| s.frame);
        if at + 1 < count {
            stage.input();
            stage.view_mut(app)?.apply(Command::Scroll(1));
            // The time limit is for one image, not for all.
            stage.restart_clock();
            return Ok(false);
        }
        stage.note = Some(format!("{count} images one by one"));
        Ok(true)
    }
}

/// Changes how the image is shown.
pub struct Change {
    name: &'static str,
    commands: Vec<Command>,
    changes_window: bool,
    before: Option<viewer_engine::ViewState>,
}

impl Change {
    pub fn new(name: &'static str, commands: Vec<Command>) -> Self {
        Self {
            name,
            commands,
            changes_window: false,
            before: None,
        }
    }

    pub fn window() -> Self {
        let drag = Command::DragWindow {
            dx: 60.0,
            dy: -40.0,
        };
        Self {
            changes_window: true,
            ..Self::new("window-level", vec![drag])
        }
    }

    fn turn() -> Self {
        let commands = vec![
            Command::ToggleInvert,
            Command::FlipHorizontal,
            Command::Rotate(std::f64::consts::FRAC_PI_2),
        ];
        Self::new("invert-flip-rotate", commands)
    }

    fn zoom() -> Self {
        let commands = vec![
            Command::ZoomAbout {
                factor: 2.5,
                anchor: [100.0, 100.0],
            },
            Command::Pan { dx: 40.0, dy: 25.0 },
        ];
        Self::new("zoom-pan", commands)
    }

    fn reset() -> Self {
        Self::new("reset", vec![Command::Reset])
    }
}

impl Step for Change {
    fn name(&self) -> String {
        self.name.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        self.before = stage.state(app);
        let view = stage.view_mut(app)?;
        for command in &self.commands {
            view.apply(command.clone());
        }
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let settled = stage.settled(app);
        let content = stage.view(app).and_then(StudyView::active);
        let has_window = content.is_some_and(|c| c.viewport.windowing().is_some());
        if settled && self.changes_window && has_window && stage.state(app) == self.before {
            return Err("the window did not change".into());
        }
        Ok(settled)
    }
}

struct Layout(u32, u32);

impl Step for Layout {
    fn name(&self) -> String {
        format!("layout-{}x{}", self.0, self.1)
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.set_layout(stage.view.ok_or("no open study")?, self.0, self.1);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && app.pictures_ready())
    }
}

/// The number is the round.
pub struct TearOff(pub u32);

impl Step for TearOff {
    fn name(&self) -> String {
        format!("own-window-{}", self.0)
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        stage.set_own_window(app, true)?;
        main_size(ctx, room(ctx) * vec2(0.5, 1.0) - vec2(8.0, 0.0));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let window = stage.own_window(app).ok_or("there is no own window")?;
        let passes = stage.own_window_passes(app);
        // The first pass can be over together with the second one.
        if (1..=3).contains(&passes) {
            crate::desktop::check_places()?;
            // The window exists now. Beside the main one, so that pictures of the screen show
            // both.
            let room = room(ctx);
            for command in [
                ViewportCommand::OuterPosition(pos2(room.x * 0.5 + 8.0, 0.0)),
                ViewportCommand::InnerSize(room * vec2(0.5, 1.0) - vec2(8.0, 0.0)),
            ] {
                ctx.send_viewport_cmd_to(window, command);
            }
        }
        Ok(stage.settled(app) && passes >= 6)
    }
}

pub struct Dock(pub u32);

impl Step for Dock {
    fn name(&self) -> String {
        format!("docked-{}", self.0)
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        stage.set_own_window(app, false)?;
        main_size(ctx, room(ctx));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if stage.own_window(app).is_some() {
            return Err("it is still in its own window".into());
        }
        Ok(stage.settled(app))
    }
}

/// Windows tells all windows about a changed setting, for example the scale of the screen.
/// The title bars have to be dark after that, also if something made them bright, and also
/// those of windows that are not active.
#[cfg(windows)]
#[derive(Default)]
struct SettingsChange {
    /// The title bars were given the colours of Windows.
    undone: Option<std::time::Instant>,
    before: Vec<crate::desktop::Title>,
    announced: Option<std::time::Instant>,
}

/// The bars change their colour slowly.
#[cfg(windows)]
const TITLE_TIME: Duration = Duration::from_secs(1);

#[cfg(windows)]
impl Step for SettingsChange {
    fn name(&self) -> String {
        "settings-change".into()
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<(), String> {
        crate::desktop::undo_titles();
        self.undone = Some(std::time::Instant::now());
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        let over = |t: Option<std::time::Instant>| t.is_some_and(|t| t.elapsed() > TITLE_TIME);
        if self.announced.is_none() && over(self.undone) {
            self.before = crate::desktop::titles()?;
            crate::desktop::announce_settings();
            self.announced = Some(std::time::Instant::now());
        }
        Ok(over(self.announced))
    }

    fn check(&mut self, stage: &mut Stage, _: &mut App, _: &[Picture]) -> Result<(), String> {
        let titles = crate::desktop::titles()?;
        let text = format!("title bars before {:.0?}, after {titles:.0?}", self.before);
        stage.note = Some(text.clone());
        if titles.len() < 2 || titles.iter().all(|t| t.active) {
            return Err(format!("needs two windows, one not active: {text}"));
        }
        for title in &titles {
            match title.brightness {
                None => return Err(format!("another window covers a title bar: {text}")),
                Some(b) if b > 100.0 => return Err(format!("a title bar is bright: {text}")),
                Some(_) => {}
            }
        }
        Ok(())
    }
}

struct Minimise;

impl Step for Minimise {
    fn name(&self) -> String {
        "minimised".into()
    }

    fn hidden(&self) -> bool {
        true
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        to_main(ctx, ViewportCommand::Minimized(true));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if ctx.input(|i| i.viewport().minimized) != Some(true) {
            return Ok(false);
        }
        if stage.own_window(app).is_none() {
            return Ok(true);
        }
        stage.note = Some("the own window is still drawn".into());
        Ok(stage.own_window_passes(app) >= 5)
    }
}

struct Restore;

impl Step for Restore {
    fn name(&self) -> String {
        "restored".into()
    }

    /// While macOS brings a window back, the first frames of this program take 2.2, 1.7 and
    /// 0.6 s (measured 2026-12-24, the same in six runs). Windows has no such gaps.
    fn slow_by_nature(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        to_main(ctx, ViewportCommand::Minimized(false));
        to_main(ctx, ViewportCommand::Focus);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        Ok(ctx.input(|i| i.viewport().minimized) != Some(true) && stage.settled(app))
    }
}

struct Maximise(bool);

impl Step for Maximise {
    fn name(&self) -> String {
        if self.0 { "maximised" } else { "normal-size" }.into()
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        to_main(ctx, ViewportCommand::Maximized(self.0));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        let now = ctx.input(|i| i.viewport().maximized) == Some(true);
        Ok(now == self.0 && stage.settled(app))
    }
}

/// Compares the screen with the reference on the CPU, at one screen pixel per image pixel.
pub struct Pixels;

/// Nothing is written on the images and nothing floats above them, or the controls are there
/// again.
pub fn only_images(app: &mut App, on: bool) {
    let settings = &mut app.settings_mut().viewer;
    settings.controls_hidden = on;
    if on {
        settings.annotations = false;
    }
}

/// The largest difference of 255 in these rows and columns of an image, and how many pixels
/// were compared.
pub fn compare(
    picture: &egui::ColorImage,
    area: &Expected,
    rows: impl Iterator<Item = usize>,
    columns: std::ops::Range<usize>,
) -> Result<(u8, usize), String> {
    let [left, top, width, _] = area.place.map(|v| v as usize);
    let (mut worst, mut compared, mut entries) = (0, 0, 0);
    for y in rows {
        for x in columns.clone() {
            let shown = picture.pixels()[(top + y) * picture.width() + left + x];
            let off = |wanted: [f64; 3]| {
                let shown = shown.to_array().into_iter();
                let each = shown.zip(wanted);
                let each = each.map(|(s, w)| s.abs_diff((w * 255.0).round() as u8));
                each.max().unwrap_or(0)
            };
            compared += 1;
            let mut least = off(area.pixels[y * width + x]);
            if least > PIXEL_TOLERANCE {
                for pixels in &area.rounded {
                    least = least.min(off(pixels[y * width + x]));
                }
                entries += usize::from(least <= PIXEL_TOLERANCE);
            }
            worst = worst.max(least);
        }
    }
    if entries > 0 {
        eprintln!(
            "   tile {}: {entries} pixels took the next colour",
            area.tile
        );
    }
    // Only where a value lies between two entries, so never many.
    if entries * 1000 > compared {
        return Err(format!(
            "{entries} of {compared} pixels have another colour"
        ));
    }
    Ok((worst, compared))
}

impl Step for Pixels {
    fn name(&self) -> String {
        "pixels".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        only_images(app, true);
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::SetZoom(Zoom::Scale(1.0)));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }

    fn check(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        pictures: &[Picture],
    ) -> Result<(), String> {
        only_images(app, false);
        let root = pictures.iter().find(|p| p.0 == ViewportId::ROOT);
        let picture = &root.ok_or("no picture of the main window")?.1;
        let scale = picture.width() as f64 / f64::from(app.width_in_points().max(1.0));
        // Along the edges are the marks for the active tile and the position.
        let border = (5.0 * scale).ceil() as usize;
        for area in stage.view(app).ok_or("no open study")?.expected()? {
            let [_, _, width, height] = area.place.map(|v| v as usize);
            let notice = area
                .notice
                .map(|n| n.map(|y| (f64::from(y) * scale) as usize));
            let rows = (border..height.saturating_sub(border))
                .filter(|y| notice.is_none_or(|[from, to]| !(from..to).contains(y)));
            let columns = border..width.saturating_sub(border);
            let (worst, compared) = compare(picture, &area, rows, columns)?;
            stage.pixels.push(PixelCheck {
                tile: area.tile,
                image: area.image,
                size: area.size,
                compared,
                largest_difference: worst,
            });
        }
        match stage.pixels.iter().map(|c| c.largest_difference).max() {
            Some(worst) if worst > PIXEL_TOLERANCE => Err(format!(
                "pixels on screen differ from the reference by up to {worst} of 255"
            )),
            _ => Ok(()),
        }
    }
}

/// The third image of each series. In the made-up data one of them is damaged.
struct Third;

impl Step for Third {
    fn name(&self) -> String {
        "third-images".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Image)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.settings_mut().viewer.annotations = true;
        let view = stage.view_mut(app)?;
        view.apply_to_all(&Command::SetZoom(Zoom::Fit));
        view.apply_to_all(&Command::GoTo(2));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app))
    }
}

pub struct CloseStudy {
    /// Goes through all studies afterwards.
    pub then_all: bool,
}

impl Step for CloseStudy {
    fn name(&self) -> String {
        "close".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        app.settings_mut().viewer.annotations = true;
        if let Some(view) = stage.view.take() {
            app.close_view(view);
        }
        app.show_studies();
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(app.browser.settled())
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        if self.then_all {
            for place in 0..app.browser.total().unwrap_or(0).min(STUDIES) {
                stage.more.push(Box::new(OpenStudy {
                    place,
                    layout: Some((2, 2)),
                    name: format!("study-{}", place + 1),
                }));
                stage.more.push(Box::new(Pixels));
                stage.more.push(Box::new(Third));
                stage.more.push(Box::new(CloseStudy { then_all: false }));
            }
        }
        Ok(())
    }
}
