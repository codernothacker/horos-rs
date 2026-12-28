//! What the UI tests share: the program without a GPU, with a library of made-up images.

use crate::app::App;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::Post;
use crate::viewer::{StudyView, ViewId};
use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use viewer_library::StudyId;

#[path = "../examples/make_test_data/main.rs"]
#[allow(dead_code)]
pub mod make_test_data;

pub const SLICES: u32 = 20;

thread_local! {
    /// Results wait in the queue while this is set, and frames are drawn all the same.
    pub static HOLD: Cell<bool> = const { Cell::new(false) };
}

/// Held by every test that uses an adapter. The budget for its memory is one for the whole
/// process, and a software adapter needs all of the processor for one of them.
pub static GPU: Mutex<()> = Mutex::new(());

pub type Program = Harness<'static, Option<App>>;

/// With the table of studies, unless the library was used before.
pub fn start(library: PathBuf, import: Vec<PathBuf>) -> Program {
    let settings = library.join("viewer-settings.json");
    if !settings.exists() {
        // Some tests begin with a place where no library can be.
        let _ = std::fs::create_dir_all(&library);
        let _ = std::fs::write(settings, r#"{"browser":{"view":"table"}}"#);
    }
    Harness::builder()
        .with_size([1200.0, 800.0])
        .build_ui_state(
            move |ui, whole: &mut Option<App>| {
                let app = whole.get_or_insert_with(|| {
                    App::new(ui.ctx(), library.clone(), import.clone()).expect("threads start")
                });
                if !HOLD.get() {
                    app.logic(ui.ctx());
                }
                if app.can_change()
                    && let Some(old) = whole.take()
                {
                    *whole = Some(old.change(ui.ctx()).expect("threads start"));
                }
                let app = whole.as_mut().expect("the app has started");
                app.ui(ui);
            },
            None,
        )
}

/// A program with the made-up studies.
pub fn with_studies(folder: &Path) -> Program {
    with_data(folder, 3, |data| make_test_data::base::make(data, SLICES))
}

/// A program with other studies, for example those of a part of the flow.
pub fn with_data(
    folder: &Path,
    studies: u32,
    make: impl Fn(&Path) -> std::io::Result<usize>,
) -> Program {
    let data = folder.join("data");
    make(&data).unwrap();
    let mut p = start(folder.join("library"), vec![data]);
    until(&mut p, "import", |a| a.report.is_some());
    until(&mut p, "list", |a| a.browser.total() == Some(studies));
    p
}

pub fn app(p: &mut Program) -> &mut App {
    p.state_mut().as_mut().expect("the app has started")
}

pub fn until(p: &mut Program, what: &str, done: impl Fn(&App) -> bool) {
    let started = Instant::now();
    loop {
        p.step();
        let a = app(p);
        if done(a) && (a.browser.settled() || !a.library_open()) {
            p.step();
            return;
        }
        // Nothing else can happen then.
        assert!(
            a.library_error().is_none(),
            "{what}: {:?}",
            a.library_error()
        );
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "{what}: {}; {}",
            a.browser.waits_for(),
            a.features.print.waits_for()
        );
        std::thread::sleep(Duration::from_millis(3));
    }
}

pub fn view(a: &App) -> Option<&StudyView> {
    (1..100).rev().find_map(|n| a.view(ViewId(n)))
}

/// Opens a study by clicking its row and pressing Enter.
pub fn open(p: &mut Program, name: &str) {
    // The history at the right of the list may have the study as well.
    let left = |n: &egui_kittest::Node| n.rect().left();
    let rows = p.query_all_by_label_contains(name);
    let row = rows.min_by(|a, b| left(a).total_cmp(&left(b)));
    row.expect("the study in the list").click();
    p.step();
    p.key_press(Key::Enter);
    until(p, "study", |a| view(a).is_some_and(StudyView::settled));
}

/// Clicks a tool, wherever the width of the window has put it.
pub fn tool(p: &mut Program, name: &str) {
    if p.query_by_label(name).is_none() {
        p.get_by_label(crate::overflow::MORE).click();
        p.run_steps(4);
        p.get_by_label(name).scroll_to_me();
        p.run_steps(4);
    }
    p.get_by_label(name).click();
    p.run_steps(2);
    if p.query_by_label(crate::overflow::MORE).is_some() && egui::Popup::is_any_open(&p.ctx) {
        p.key_press(Key::Escape);
        p.run_steps(2);
    }
}

/// The menu bar comes when Alt is pressed alone.
pub fn show_menu_bar(p: &mut Program) {
    if app(p).has_menu_bar() {
        return;
    }
    for held in [Modifiers::ALT, Modifiers::NONE] {
        p.event(Event::ModifiersChanged(held));
        p.run_steps(2);
    }
    assert!(app(p).has_menu_bar());
}

/// Clicks an entry of a menu.
pub fn choose(p: &mut Program, menu: &str, entry: &str) {
    open_menu(p, menu);
    p.get_by_label(entry).click();
    p.run_steps(3);
}

/// Opens a menu of the toolbar, wherever the width of the window has put it.
pub fn open_menu(p: &mut Program, menu: &str) {
    if p.query_by_label(menu).is_none() {
        p.get_by_label(crate::overflow::MORE).click();
        p.run_steps(4);
        entry_with_menu(p, menu);
    } else {
        p.get_by_label(menu).click();
    }
    p.run_steps(4);
}

/// Clicks an entry that has a menu itself. Its name ends with an arrow.
pub fn entry_with_menu(p: &mut Program, name: &str) {
    use egui_kittest::kittest::NodeT;
    let is_it = |n: &egui_kittest::Node| {
        let node = n.accesskit_node();
        let label = node.label().unwrap_or_default();
        node.role() == egui::accesskit::Role::Button && label.starts_with(name)
    };
    let find = |p: &Program, work: fn(&egui_kittest::Node)| {
        let mut found = p.get_all_by_label_contains(name).filter(is_it);
        work(&found.next().expect("an entry with a menu"));
    };
    find(p, |n| n.scroll_to_me());
    p.run_steps(4);
    find(p, |n| n.click());
}

/// Image number from 1, width of the window, and whether that image is really shown.
pub fn shown(p: &mut Program) -> (usize, f64, bool) {
    until(p, "image", |a| view(a).is_some_and(StudyView::settled));
    let content = view(app(p)).unwrap().active().expect("an open series");
    let number = content.viewport.state().frame + 1;
    let width = content.viewport.windowing().map_or(0.0, |w| w.window.width);
    let is_shown = content.shown().map(|(i, _)| i + 1) == Some(number);
    (number, width, is_shown)
}

pub fn wheel(p: &mut Program, lines: f32, modifiers: Modifiers) {
    p.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, lines),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers,
    });
    p.step();
}

pub fn drag(p: &mut Program, button: PointerButton, from: Pos2, by: egui::Vec2) {
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    p.hover_at(from);
    p.step();
    p.event(press(from, true));
    p.step();
    for part in [0.5, 1.0] {
        p.hover_at(from + by * part);
        p.step();
    }
    p.event(press(from + by, false));
    p.step();
}

/// Files of the made-up studies that can be imported, with this many CT slices.
pub fn good_files(slices: u32) -> u64 {
    u64::from(slices) + 12 + 24 + 3 + 5
}

pub fn images_in_list(p: &mut Program) -> u64 {
    let total = app(p).browser.total().unwrap();
    let rows = (0..total).map(|i| u64::from(app(p).browser.row(i).unwrap().image_count));
    rows.sum()
}

/// A feature that notes how it is called. Its tab 1 shows a button that answers from another
/// thread.
#[derive(Default)]
pub struct Probe {
    pub calls: Vec<String>,
    pub answers: Vec<u32>,
    pub imported: Vec<StudyId>,
    pub last: Option<(bool, bool, bool)>,
    /// What it is busy with when the program ends.
    pub busy: Option<&'static str>,
    pub warning: Option<&'static str>,
    mail: Option<(Post<u32>, Receiver<u32>)>,
}

impl Feature for Probe {
    fn warning(&self) -> Option<(String, String)> {
        self.warning.map(|w| (w.into(), "Why".into()))
    }

    fn name(&self) -> &'static str {
        "Probe"
    }

    fn title(&self, tab: u32) -> String {
        format!("Probe tab {tab}")
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.calls.push("start".into());
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, _: &mut FeatureContext) {
        let (_, mail) = self.mail.as_ref().expect("started first");
        self.answers.extend(mail.try_iter());
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        self.calls.push(format!("{command:?}"));
        cx.services.ask(Request::Show(FeatureTab(Kind::Probe, 1)));
    }

    fn imported(&mut self, studies: &[StudyId], _: &mut FeatureContext) {
        self.imported.extend(studies);
    }

    fn ui(&mut self, tab: u32, ui: &mut egui::Ui, cx: &mut FeatureContext) {
        self.last = Some((cx.own_window, cx.keys, cx.full_screen));
        if ui.button(format!("Work of tab {tab}")).clicked() {
            let post = self.mail.as_ref().expect("started").0.clone();
            let work = move |_: &crate::tasks::Bus| post.send(tab);
            cx.services.tasks.detached("probe", work).unwrap();
        }
    }

    fn tab_closed(&mut self, tab: u32) {
        self.calls.push(format!("closed {tab}"));
    }

    fn status(&mut self, ui: &mut egui::Ui, _: &mut FeatureContext) {
        ui.label("Probe status");
    }

    fn has_status(&self) -> bool {
        true
    }

    fn begin_close(&mut self) {
        self.calls.push("begin close".into());
    }

    fn closing(&self) -> Option<&'static str> {
        self.busy
    }

    fn save(&self) -> Value {
        json!({ "answers": self.answers })
    }

    fn restore(&mut self, saved: &Value, _: &mut FeatureContext) {
        self.calls.push(format!("restore {saved}"));
    }
}

/// What is written in a part of the window, without the copies that make the outline.
pub fn texts(p: &Program, rect: egui::Rect) -> Vec<String> {
    let shapes = p.output().shapes.iter();
    let inside = shapes.filter(|s| rect.expand(2.0).contains_rect(s.clip_rect));
    let text = |s: &egui::epaint::ClippedShape| match &s.shape {
        egui::Shape::Text(text) if text.override_text_color.is_none() => {
            Some(text.galley.text().to_owned())
        }
        _ => None,
    };
    inside.filter_map(text).collect()
}

/// The rulers in a part of the window: the ends of the line, and the millimetres that the label
/// says. A label belongs to the line that ends next to it.
pub fn rulers(p: &Program, rect: egui::Rect) -> Vec<([Pos2; 2], f64)> {
    let colors = [crate::mpr::draw::SCALE, crate::theme::ANNOTATION];
    let mut lines = Vec::new();
    let mut labels = Vec::new();
    let inside =
        |clipped: &&egui::epaint::ClippedShape| rect.expand(2.0).contains_rect(clipped.clip_rect);
    for clipped in p.output().shapes.iter().filter(inside) {
        match &clipped.shape {
            egui::Shape::LineSegment { points, stroke } if colors.contains(&stroke.color) => {
                lines.push(*points);
            }
            // Marks along a path are smaller. They have a unit, too, and no line.
            egui::Shape::Text(text) if text.galley.job.sections[0].format.font_id.size > 10.2 => {
                let mut words = text.galley.text().split_whitespace();
                let number = words.next().and_then(|n| n.parse::<f64>().ok());
                let unit = match words.next() {
                    Some("cm") => 10.0,
                    Some("mm") => 1.0,
                    Some("µm") => 0.001,
                    _ => continue,
                };
                if !["", "across", "along this scale"]
                    .contains(&words.collect::<Vec<_>>().join(" ").as_str())
                {
                    continue;
                }
                // Without the copies that make the outline.
                if let Some(number) = number.filter(|_| text.override_text_color.is_none()) {
                    let place = egui::Rect::from_min_size(text.pos, text.galley.size());
                    labels.push((place, number * unit));
                }
            }
            _ => {}
        }
    }
    let long = |l: &[Pos2; 2]| l[0].distance(l[1]);
    let all = labels.into_iter().map(|(place, mm)| {
        let near = lines.iter().filter(|l| place.distance_to_pos(l[1]) < 16.0);
        let line = near.max_by(|a, b| long(a).total_cmp(&long(b)));
        (*line.expect("a ruler at the label"), mm)
    });
    all.collect()
}
