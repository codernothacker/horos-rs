//! Steps for several databases: the list, another one, back again, and what is refused. The
//! others are made beside the pictures, and so is the list, so nothing of this computer changes.

use super::browser::{Do, idle};
use super::data::{File, Size};
use super::{Step, pacs};
use crate::app::App;
use crate::browser::{Request, View};
use crate::databases::{Known, plain};
use crate::pacs::Reach;
use crate::settings::Settings;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use viewer_library::Library;
use viewer_pacs::ListenerState;

type Begin = fn(&mut App) -> Result<(), String>;
type End = fn(&mut App) -> Result<Option<String>, String>;

const TEACHING: &str = "Teaching";

pub fn steps() -> Vec<Box<dyn Step>> {
    let step = |name, begin: Begin, end: End| -> Box<dyn Step> { Box::new(Do(name, begin, end)) };
    let size = |wide| -> Box<dyn Step> { Box::new(Size(wide)) };
    vec![
        step("table", table, idle),
        Box::new(File("list", list, settled)),
        size(2752.0),
        size(1600.0),
        size(1000.0),
        step("missing", |app| open(app, "Archive 2023"), refused),
        step("in-use", |app| open(app, "Ward"), refused),
        step("rename", rename, settled),
        step("listener", listen, listens),
        step("question", with_a_study, asks),
        size(1000.0),
        size(1600.0),
        step("other", agree, |app| is(app, TEACHING)),
        step("other-in-list", show, settled),
        step("question-back", |app| open(app, "Studies"), asks),
        step("back", agree, |app| is(app, "Studies")),
        Box::new(File("new", new, asks)),
        step("new-question", make, asks),
        step("new-open", agree, |app| is(app, "New")),
    ]
}

fn folder(app: &App, name: &str) -> Result<PathBuf, String> {
    let all = app.databases.list.known.iter();
    let mut found = all.filter(|k| k.name() == name).map(|k| k.folder.clone());
    found
        .next_back()
        .ok_or(format!("{name} is not in the list"))
}

fn table(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Table;
    app.settings_mut().browser.albums = true;
    Ok(())
}

/// One that is empty, one that somebody else has open, and one that is gone.
fn list(app: &mut App, dir: &Path) -> Result<(), String> {
    let of = |name: &str| dir.join("databases").join(name);
    let mut known = vec![Known {
        folder: plain(app.folder()),
        name: "Studies".into(),
    }];
    for name in [TEACHING, "Ward"] {
        let library = Library::open(of(name)).map_err(|e| e.to_string())?;
        let mut settings = Settings::default();
        settings.browser.view = View::Table;
        settings.save(library.root()).map_err(|e| e.to_string())?;
        if name == "Ward" {
            // Until the end of the program.
            std::mem::forget(library);
        }
    }
    for name in [TEACHING, "Ward", "Archive 2023"] {
        known.push(Known {
            folder: plain(&of(name)),
            name: name.into(),
        });
    }
    app.databases.list.known = known;
    app.databases.save();
    show(app)
}

fn show(app: &mut App) -> Result<(), String> {
    app.browser_request(Request::Databases(None));
    Ok(())
}

fn open(app: &mut App, name: &str) -> Result<(), String> {
    let folder = folder(app, name)?;
    app.browser_request(Request::Databases(Some(folder)));
    Ok(())
}

fn with_a_study(app: &mut App) -> Result<(), String> {
    let study = app.browser.row(0).ok_or("no study")?.id;
    app.open(study, None).ok_or("the study did not open")?;
    open(app, TEACHING)
}

fn rename(app: &mut App) -> Result<(), String> {
    let folder = folder(app, TEACHING)?;
    app.databases.begin_rename(folder);
    Ok(())
}

/// For programs on this computer only, at a port that nobody has.
fn listen(app: &mut App) -> Result<(), String> {
    let free = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
    let port = free.map_err(|e| e.to_string())?.port();
    pacs::with(app, |desk, _| {
        let form = desk.nodes.listener.as_mut().ok_or("no settings")?;
        (form.enabled, form.reach, form.port) = (true, Reach::Here, port.to_string());
        desk.nodes.save_listener(&desk.common, false);
        Ok(())
    })
}

fn listens(app: &mut App) -> Result<Option<String>, String> {
    pacs::with(app, |desk, _| match desk.common.listener {
        ListenerState::Running { exposed: true, .. } => Err("it is open to others".into()),
        ListenerState::Failed(why) => Err(why.to_string()),
        ListenerState::Running { .. } => Ok(Some(String::new())),
        _ => Ok(None),
    })
}

fn settled(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.databases.trouble() {
        return Err(e.to_owned());
    }
    let ready = app.databases.is_shown() && app.databases.is_settled();
    Ok(ready.then(String::new))
}

fn refused(app: &mut App) -> Result<Option<String>, String> {
    if app.databases.asks() {
        return Err("it was opened".into());
    }
    let why = app.databases.trouble();
    Ok(why.map(|_| "refused, and the first one is still open".to_owned()))
}

fn asks(app: &mut App) -> Result<Option<String>, String> {
    if let Some(e) = app.databases.trouble() {
        return Err(e.to_owned());
    }
    Ok(app.databases.asks().then(String::new))
}

fn agree(app: &mut App) -> Result<(), String> {
    app.agree_to_change();
    Ok(())
}

fn is(app: &mut App, name: &str) -> Result<Option<String>, String> {
    if let Some(e) = app.library_error() {
        return Err(e.to_owned());
    }
    if !app.library_open() || app.databases.name() != name {
        return Ok(None);
    }
    idle(app)
}

/// An empty folder that the user has chosen.
fn new(app: &mut App, dir: &Path) -> Result<(), String> {
    let folder = dir.join("databases/New");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    app.add_database(folder);
    Ok(())
}

fn make(app: &mut App) -> Result<(), String> {
    app.make_database();
    Ok(())
}
