//! Steps for what the study list can do beyond the base. Data:
//! `examples/make_test_data/browser.rs`.

use super::{Picture, Stage, Step};
use crate::app::App;
use crate::browser::Clean;
use crate::timing::Action;
use eframe::egui::{self, ViewportCommand, ViewportId, vec2};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use viewer_library::{AlbumKind, StudyFilter, StudySort};

/// Studies in the library when this part began.
static ALL: AtomicU32 = AtomicU32::new(0);

pub(super) type Begin = fn(&mut App) -> Result<(), String>;
/// `None` while it is not done, else a line for the report.
pub(super) type End = fn(&mut App) -> Result<Option<String>, String>;

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let mut steps = vec![
        step("menu-bar", menu_bar, idle),
        Box::new(Menu(Some(20.0))),
        Box::new(Menu(None)),
        step("small-pictures", small_pictures, pictures),
        step("series-in-list", open_study, series_shown),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1920.0)),
        Box::new(Narrow(1200.0)),
        step("series-line", choose_series, images_shown),
        step("study-closed", close_study, idle),
        Box::new(LastStudy),
        Box::new(Scroll(None)),
    ];
    steps.extend(keys());
    steps.extend([
        step("select-all", select_all, all_selected),
        step("album", make_album, album_is_there),
        step("album-shown", show_album, three),
        step("smart-album-editor", edit_smart, idle),
        step("smart-album", save_smart, smart_is_shown),
        step("filters", filter, some),
        step("delete-question", ask_delete, idle),
        step("delete-cancelled", cancel, nothing_deleted),
        step("delete", delete, one_less),
        step("conflicts", decide, compared),
        step("conflict-solved", use_new, still_three),
        step("clean-up", clean_up, found),
        step("default-albums", default_albums, albums_are_there),
        step("comment-question", ask_comment, idle),
        step("columns-of-horos", save_comment, columns_shown),
        step("columns-as-before", usual_columns, idle),
        Box::new(Narrow(480.0)),
        Box::new(Narrow(1200.0)),
    ]);
    steps
}

/// Opens the menu at this place of the menu bar, or closes it.
struct Menu(Option<f32>);

impl Step for Menu {
    fn name(&self) -> String {
        match self.0 {
            Some(_) => "menu-open".into(),
            None => "menu-closed".into(),
        }
    }

    fn begin(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let modifiers = egui::Modifiers::NONE;
        let events = match self.0 {
            Some(x) => {
                let pos = egui::pos2(x, 12.0);
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                };
                vec![egui::Event::PointerMoved(pos), button(true), button(false)]
            }
            None => vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
        };
        super::send_events(ctx, events);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        Ok(egui::Popup::is_any_open(ctx) == self.0.is_some())
    }
}

/// It is hidden until somebody wants it.
fn menu_bar(app: &mut App) -> Result<(), String> {
    app.settings_mut().program.menu_bar = true;
    Ok(())
}

fn select_all(app: &mut App) -> Result<(), String> {
    app.browser.select_all();
    Ok(())
}

fn decide(app: &mut App) -> Result<(), String> {
    app.browser.decide();
    Ok(())
}

fn small_pictures(app: &mut App) -> Result<(), String> {
    app.browser.clear_filters();
    if !app.browser.sorted_by(StudySort::StudyDate) {
        app.browser.sort(StudySort::StudyDate);
    }
    Ok(())
}

fn pictures(app: &mut App) -> Result<Option<String>, String> {
    if !app.browser.settled() {
        return Ok(None);
    }
    ALL.store(app.browser.total().unwrap_or(0), Ordering::Relaxed);
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.select(0, study);
    let series = app.browser.preview().map_or(0, <[_]>::len);
    Ok((series > 0 && app.pictures_ready()).then(|| format!("{series} series")))
}

/// The first study and its series below it.
fn open_study(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.select(0, study);
    app.browser.set_open(0, study, true);
    Ok(())
}

fn series_shown(app: &mut App) -> Result<Option<String>, String> {
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    let series = app.browser.series_of(study).len();
    Ok(idle(app)?
        .filter(|_| series > 0)
        .map(|_| format!("{series} series below the study")))
}

fn choose_series(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    let series = app.browser.series_of(study).iter();
    let most = series.max_by_key(|s| s.frame_count).ok_or("no series")?.id;
    app.browser.select_series(0, study, most, false);
    Ok(())
}

fn images_shown(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    Ok(ready
        .and(app.browser.large_image())
        .map(|(image, all)| format!("image {} of {all} is large", image + 1)))
}

fn close_study(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.set_open(0, study, false);
    Ok(())
}

/// Everything asked for is on the screen, with the time of the latest query.
pub(super) fn idle(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.browser.trouble() {
        return Err(e.to_owned());
    }
    let ready = app.browser.idle() && app.pictures_ready();
    Ok(ready.then(|| {
        let studies = app.browser.total().unwrap_or(0);
        format!("{studies} studies, query {:.1} ms", app.browser.query_ms())
    }))
}

fn expect(app: &mut App, studies: u32) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    match app.browser.total() {
        Some(n) if n != studies && ready.is_some() => {
            Err(format!("{n} studies instead of {studies}"))
        }
        _ => Ok(ready),
    }
}

fn all_selected(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let (all, selected) = (app.browser.total(), app.browser.selected().len());
    if ready.is_some() && all != Some(selected as u32) {
        return Err(format!("{selected} of {all:?} selected"));
    }
    Ok(ready)
}

fn make_album(app: &mut App) -> Result<(), String> {
    let three = (0..3).map(|i| app.browser.row(i).map(|r| r.id)).collect();
    let three = Option::<Vec<_>>::ok_or(three, "too few studies")?;
    app.browser.create_album("Teaching", three);
    Ok(())
}

fn album_is_there(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let mut albums = app.browser.album_list().iter();
    let there = albums.any(|a| a.name == "Teaching" && a.study_count == 3);
    Ok(ready.filter(|_| there))
}

fn show_album(app: &mut App) -> Result<(), String> {
    let album = app.browser.album_list().first().ok_or("no album")?.id;
    app.browser.show_album(Some(album));
    Ok(())
}

fn three(app: &mut App) -> Result<Option<String>, String> {
    expect(app, 3)
}

fn knees() -> StudyFilter {
    StudyFilter {
        description: "knee".into(),
        modalities: vec!["MR".into()],
        ..Default::default()
    }
}

fn edit_smart(app: &mut App) -> Result<(), String> {
    app.browser.show_album(None);
    app.browser.edit_smart_album(None, "MR knees", &knees());
    Ok(())
}

fn save_smart(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    app.browser.save_smart_album(None, "MR knees", knees());
    Ok(())
}

fn smart_is_shown(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let mut albums = app.browser.album_list().iter();
    let smart = albums.find(|a| matches!(a.kind, AlbumKind::Smart(_)));
    let Some((id, count)) = smart.map(|a| (a.id, a.study_count)) else {
        return Ok(None);
    };
    app.browser.show_album(Some(id));
    match app.browser.total() {
        Some(n) if n == count && app.browser.settled() && n > 0 => Ok(ready),
        _ => Ok(None),
    }
}

fn filter(app: &mut App) -> Result<(), String> {
    app.browser.show_album(None);
    app.browser.search("chest");
    app.browser.set_filters_visible(true);
    Ok(())
}

fn some(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    if ready.is_some() && app.browser.total() == Some(0) {
        return Err("nothing was found".into());
    }
    Ok(ready)
}

fn ask_delete(app: &mut App) -> Result<(), String> {
    app.browser.set_filters_visible(false);
    // One that is in no other step.
    let study = app.browser.row(5).ok_or("no such study")?.id;
    app.browser.select(5, study);
    app.browser.ask_delete();
    Ok(())
}

fn cancel(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    app.browser.clear_filters();
    app.browser.refresh();
    Ok(())
}

fn nothing_deleted(app: &mut App) -> Result<Option<String>, String> {
    expect(app, ALL.load(Ordering::Relaxed))
}

/// Of the study at the same place as in the question before.
fn delete(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(5).ok_or("no such study")?.id;
    app.browser.select(5, study);
    app.browser.ask_delete();
    Ok(())
}

fn one_less(app: &mut App) -> Result<Option<String>, String> {
    let before = ALL.load(Ordering::Relaxed);
    if app.browser.asks() {
        if app.browser.idle() {
            app.browser.confirm_delete()?;
        }
        return Ok(None);
    }
    let ready = idle(app)?;
    Ok(ready.filter(|_| app.browser.total() == Some(before - 1)))
}

fn compared(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let n = app.browser.conflicts().len();
    Ok(ready
        .filter(|_| app.browser.compared())
        .map(|_| format!("{n} conflicts")))
}

fn use_new(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    let first = app.browser.conflicts();
    app.browser.use_new(*first.first().ok_or("no conflict")?);
    Ok(())
}

/// The file that was in use is now the one to decide about.
fn still_three(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let n = app.browser.conflicts().len();
    Ok(ready.filter(|_| n == 3))
}

fn clean_up(app: &mut App) -> Result<(), String> {
    app.browser.show_found(&Clean {
        older_than_days: Some(30),
        ..Default::default()
    });
    Ok(())
}

fn found(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let found = app.browser.found();
    // Studies that were just imported are never proposed.
    Ok(ready.and(found).map(|n| format!("{n} would be deleted")))
}

fn default_albums(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    app.browser.create_default_albums();
    Ok(())
}

fn albums_are_there(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let albums = app.library().ok_or("no library")?.albums();
    let names: Vec<String> = albums
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|a| a.name)
        .collect();
    let there = ["Just Added (last hour)", "Yesterday CT"].map(|n| names.iter().any(|a| a == n));
    Ok(ready
        .filter(|_| there == [true; 2])
        .map(|_| format!("{} albums", names.len())))
}

fn ask_comment(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    app.browser.select(0, study);
    app.browser.edit_comment();
    Ok(())
}

fn save_comment(app: &mut App) -> Result<(), String> {
    app.browser.close_dialog();
    let study = app.browser.row(0).ok_or("the library is empty")?.id;
    let library = app.library().ok_or("no library")?;
    for number in 2..=4 {
        let text = format!("Example {number}");
        let done = library.set_more_comment(study, number, &text);
        done.map_err(|e| e.to_string())?;
    }
    let album = library.albums().map_err(|e| e.to_string())?;
    let album = album.iter().find(|a| a.kind == AlbumKind::Manual);
    let album = album.ok_or("no album")?.id;
    let done = library.add_to_album(album, &[study]);
    done.map_err(|e| e.to_string())?;
    app.settings_mut().browser.columns = crate::browser::more_columns();
    app.browser.refresh();
    Ok(())
}

fn columns_shown(app: &mut App) -> Result<Option<String>, String> {
    let ready = idle(app)?;
    let row = app.browser.row(0).ok_or("the library is empty")?;
    let there = row.more_comments[2] == "Example 4" && !row.albums.is_empty();
    Ok(ready.filter(|_| there))
}

fn usual_columns(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.columns.clear();
    Ok(())
}

/// A command, and when its result is there.
pub(super) struct Do(pub &'static str, pub Begin, pub End);

impl Step for Do {
    fn name(&self) -> String {
        self.0.into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.1)(app)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let done = (self.2)(app)?;
        let ready = done.is_some();
        stage.note = done.or(stage.note.take());
        Ok(ready)
    }

    fn check(&mut self, _: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        // The first pictures show it, the later ones would be full of it.
        app.browser.close_notes();
        Ok(())
    }
}

type KeysEnd = fn(&mut App, &egui::Context) -> Result<bool, String>;

/// Keys that a user presses in the list, as the system sends them.
struct Press(
    &'static str,
    fn(&mut App) -> Result<Vec<egui::Event>, String>,
    KeysEnd,
);

fn pressed(key: egui::Key) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .into()
}

impl Step for Press {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        super::send_events(ctx, (self.1)(app)?);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<bool, String> {
        (self.2)(app, ctx)
    }
}

const TYPED: &str = "Written in the list";
/// The line that the typed name leads to.
static NAMED: AtomicU32 = AtomicU32::new(0);

/// A line below the first one and the whole name in it. Many patients of the test data share the
/// first word, which rightly leads to the first of them.
pub(crate) fn name_to_type(browser: &crate::browser::Browser) -> Option<(u32, String)> {
    let last = browser.total()?.saturating_sub(1);
    let (at, row) = [last, 1]
        .into_iter()
        .filter(|at| *at > 0)
        .find_map(|at| Some((at, browser.row(at)?)))?;
    Some((at, viewer_library::display_name(&row.patient_name)))
}

/// At the width of these steps the comments are not among the usual columns.
fn comment_column(app: &mut App) -> Result<(), String> {
    use crate::browser::{Column, Shown};
    let columns = [Column::Name, Column::Id, Column::Comment];
    app.settings_mut().browser.columns = columns.map(Shown::from).to_vec();
    Ok(())
}

/// What the keys do in the list.
fn keys() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(Press(
            "type-a-name",
            |app| {
                let (at, name) = name_to_type(&app.browser).ok_or("too few studies")?;
                NAMED.store(at, Ordering::Relaxed);
                Ok(name.chars().map(|c| egui::Event::Text(c.into())).collect())
            },
            |app, _| {
                if app.browser.nobody_named() {
                    return Err("no name begins with these letters".into());
                }
                let there = app.browser.focus_place() == Some(NAMED.load(Ordering::Relaxed));
                Ok(app.browser.idle() && there)
            },
        )),
        Box::new(Do("comment-column", comment_column, idle)),
        Box::new(Press(
            "comment-field",
            |_| Ok(pressed(egui::Key::F2)),
            |app, ctx| Ok(app.browser.is_writing() && ctx.text_edit_focused()),
        )),
        Box::new(Press(
            "comment-typed",
            |_| {
                let mut events = vec![egui::Event::Text(TYPED.into())];
                events.extend(pressed(egui::Key::Enter));
                Ok(events)
            },
            |app, ctx| {
                let at = app.browser.focus_place();
                let row = at.and_then(|i| app.browser.row(i));
                let kept = row.is_some_and(|r| r.comment.ends_with(TYPED));
                Ok(kept && !ctx.text_edit_focused())
            },
        )),
        Box::new(Do("usual-columns", usual_columns, idle)),
    ]
}

/// The end of a list that is read in parts.
struct LastStudy;

impl Step for LastStudy {
    fn name(&self) -> String {
        "last-study".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let total = app.browser.total().unwrap_or(0);
        app.browser
            .reveal(total.checked_sub(1).ok_or("the library is empty")?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let last = app.browser.total().unwrap_or(0).saturating_sub(1);
        let Some(study) = app.browser.row(last).map(|r| r.id) else {
            return Ok(false);
        };
        app.browser.select(last, study);
        stage.note = Some(format!("study {} selected", last + 1));
        Ok(app.browser.preview().is_some_and(|p| !p.is_empty()) && app.pictures_ready())
    }
}

/// Frames of [`Scroll`].
const SCROLLED: u32 = 100;

/// From the end of the list to its start, some rows with each frame.
struct Scroll(Option<(u32, Instant, u32)>);

impl Step for Scroll {
    fn name(&self) -> String {
        "scroll".into()
    }

    /// 400 ms for each frame. The machines of GitHub need up to 204 ms for one, without a
    /// graphics card.
    fn limit(&self) -> Duration {
        Duration::from_millis(400) * SCROLLED
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let total = app.browser.total().unwrap_or(0);
        let (at, since, frames) = self.0.get_or_insert((total, Instant::now(), 0));
        *at = at.saturating_sub(total.div_ceil(SCROLLED));
        *frames += 1;
        app.browser.reveal(*at);
        let ms = since.elapsed().as_secs_f64() * 1e3 / f64::from(*frames);
        stage.note = Some(format!("{frames} frames, {ms:.1} ms each"));
        Ok(*at == 0 && app.browser.row(0).is_some())
    }
}

/// Another width of the main window. Nothing may overlap.
pub struct Narrow(pub f32);

impl Step for Narrow {
    fn resizes(&self) -> bool {
        true
    }

    fn name(&self) -> String {
        format!("width-{:.0}", self.0)
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        app.browser.close_dialog();
        let height = if self.0 > 1500.0 { 1000.0 } else { 640.0 };
        let size = ViewportCommand::InnerSize(vec2(self.0, height));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, size);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let width = app.width_in_points();
        stage.note = Some(format!("{width:.0} points wide"));
        // A small screen may not have room for the wide one.
        let there = (width - self.0).abs() < 40.0 || (self.0 > 800.0 && width > 800.0);
        Ok(there && app.pictures_ready())
    }
}
