//! Steps for answering the searches and retrieves of nodes. Data: those of the part "pacs".
//!
//! Who asks is DCMTK: `findscu`, `movescu` and `getscu` in the folder that `VIEWER_FLOW_DCMTK`
//! names. Without it only the settings are shown.

use super::base::ShowTab;
use super::browser::Narrow;
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{FeatureTab, Kind, Request};
use crate::pacs::{Desk, Reach, SETTINGS, TRANSFERS};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use viewer_library::StudyQuery;
use viewer_pacs::{ActivityKind, ListenerState, Reason};

const PORT: u16 = 21118;
/// Where `movescu` takes the images.
const ASKER: u16 = 21119;
/// The study that is fetched, with 6 images.
const PATIENT: &str = "EX-2000";
const IMAGES: usize = 6;

fn with(app: &mut App, work: impl FnOnce(&mut Desk) -> Result<(), String>) -> Result<(), String> {
    super::pacs::with(app, |desk, _| work(desk))
}

fn desk(app: &App) -> Result<&Desk, String> {
    let desk = app.features.pacs.desk.as_ref();
    desk.ok_or_else(|| "the PACS service is missing".into())
}

fn node(app: &mut App) -> Result<(), String> {
    with(app, |d| {
        d.nodes.edit(None);
        let f = &mut d.nodes.form;
        f.name = "Workstation".into();
        f.host = "127.0.0.1".into();
        f.port = ASKER.to_string();
        f.ae_title = "ASKER".into();
        d.nodes.save(&d.common);
        Ok(())
    })
}

fn stored(app: &mut App) -> Result<bool, String> {
    let d = desk(app)?;
    match d.nodes.wrong() {
        Some(why) => Err(why.into()),
        None => Ok(d.common.nodes.len() == 1 && d.nodes.settled()),
    }
}

/// Asks, and is not answered.
fn question(app: &mut App) -> Result<(), String> {
    with(app, |d| {
        if d.common.listener != ListenerState::Off {
            return Err("the listener is not off".into());
        }
        let form = d.nodes.listener.as_mut().ok_or("no settings")?;
        if form.enabled || form.answers {
            return Err("something is switched on at the start".into());
        }
        (form.answers, form.reach) = (true, Reach::Everywhere);
        d.nodes.save_listener(&d.common, false);
        Ok(())
    })
}

fn asked(app: &mut App) -> Result<bool, String> {
    let d = desk(app)?;
    if d.common.settings.listener.answers {
        return Err("it is on without an answer".into());
    }
    Ok(d.nodes.asks.is_some())
}

/// For this computer only, which needs no question.
fn answer(app: &mut App) -> Result<(), String> {
    with(app, |d| {
        let form = d.nodes.listener.as_mut().ok_or("no settings")?;
        form.reach = Reach::Here;
        form.port = PORT.to_string();
        d.nodes.save_listener(&d.common, false);
        match &d.nodes.asks {
            Some(_) => Err("it asks about this computer".into()),
            None => Ok(()),
        }
    })
}

fn answers(app: &mut App) -> Result<bool, String> {
    let d = desk(app)?;
    let listener = &d.common.settings.listener;
    match d.common.listener {
        ListenerState::Failed(why) => Err(why.to_string()),
        ListenerState::Running { address, .. } if !address.ip().is_loopback() => {
            Err("it is open to others".into())
        }
        ListenerState::Running { .. } => match (listener.answers, listener.enabled) {
            (true, false) => Ok(true),
            _ => Err("not only answering is on".into()),
        },
        _ => Ok(false),
    }
}

type Said = Result<Output, String>;
static ASKING: Mutex<Option<Receiver<Said>>> = Mutex::new(None);

fn ask(mut command: Command) {
    let (sender, answer) = channel();
    *crate::tasks::lock(&ASKING) = Some(answer);
    std::thread::spawn(move || drop(sender.send(command.output().map_err(|e| e.to_string()))));
}

/// What the program has said, when it has ended.
fn said() -> Result<Option<(bool, String)>, String> {
    let mut asking = crate::tasks::lock(&ASKING);
    let Some(answer) = asking.as_ref().and_then(|a| a.try_recv().ok()) else {
        return Ok(None);
    };
    *asking = None;
    let output = answer?;
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    Ok(Some((output.status.success(), text)))
}

/// Everything that they have in common.
fn tool(tools: &Path, name: &str, ae_title: &str) -> Command {
    let mut command = Command::new(tools.join(name));
    command.args(["-v", "-S", "-aet", ae_title, "-aec", "VIEWER"]);
    command.args(["-k", "QueryRetrieveLevel=STUDY"]);
    command
}

fn to_us(mut command: Command) {
    command.args(["127.0.0.1", &PORT.to_string()]);
    ask(command);
}

fn find(tools: &Path, ae_title: &str) {
    let mut command = tool(tools, "findscu", ae_title);
    command.args(["-k", "StudyInstanceUID", "-k", "PatientID=EX-2*"]);
    to_us(command);
}

fn fetch(app: &App, tools: &Path, name: &'static str) -> Result<(), String> {
    let folder = folder(app, name);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let library = app.library().ok_or("no library")?;
    let rows = library.studies(&StudyQuery::default());
    let rows = rows.map_err(|e| e.to_string())?.rows;
    let study = rows.iter().find(|r| r.patient_id == PATIENT);
    let uid = study.and_then(|s| s.study_instance_uid.clone());
    let uid = uid.ok_or("a made-up study is missing")?;
    let mut command = tool(tools, name, "ASKER");
    // The files as they come.
    command.args(["+B", "-k", &format!("StudyInstanceUID={uid}"), "-od"]);
    command.arg(folder);
    if name == "movescu" {
        command.args(["-aem", "ASKER", "+P", &ASKER.to_string()]);
    }
    to_us(command);
    Ok(())
}

fn folder(app: &App, name: &str) -> PathBuf {
    app.folder().join("asked").join(name)
}

/// All that was asked for is there, and as it is here.
fn fetched(app: &mut App, name: &'static str) -> Result<bool, String> {
    match said()? {
        None => return Ok(false),
        Some((true, _)) => {}
        Some((false, text)) => return Err(format!("{name} failed: {text}")),
    }
    let folder = folder(app, name);
    let study = super::pacs::with(app, |_, cx| super::pacs::study(cx, PATIENT))?;
    super::pacs::with(app, |_, cx| super::pacs::same(cx, study, &folder, IMAGES))?;
    Ok(true)
}

fn log(app: &App, kind: ActivityKind, named: bool) -> Option<&viewer_pacs::Activity> {
    let log = &desk(app).ok()?.transfers.activity;
    log.iter()
        .find(|a| a.kind == kind && a.node.is_some() == named)
}

fn logged(app: &mut App) -> Result<bool, String> {
    let (find, get) = (ActivityKind::Answer, ActivityKind::Deliver);
    let (Some(found), Some(stranger), Some(_)) = (
        log(app, find, true),
        log(app, find, false),
        log(app, get, true),
    ) else {
        return Ok(false);
    };
    let told = (found.counts.ok, stranger.reason);
    if told != (2, Some(Reason::UnknownNode)) {
        return Err(format!("the log says {told:?}"));
    }
    let of_get = desk(app)?.transfers.activity.iter();
    let sent = of_get
        .filter(|a| a.kind == get)
        .map(|a| a.counts.ok)
        .sum::<u32>();
    Ok(sent as usize == 2 * IMAGES)
}

fn tab(name: &'static str, tab: u32) -> Box<dyn Step> {
    let ask = match tab {
        SETTINGS => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, SETTINGS))),
        _ => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, TRANSFERS))),
    };
    Box::new(ShowTab::new(name, FeatureTab(Kind::Pacs, tab), ask))
}

type Begin = Box<dyn FnMut(&mut App) -> Result<(), String>>;
type Done = Box<dyn FnMut(&mut App) -> Result<bool, String>>;

/// A step that is one command.
struct Do(&'static str, Begin, Done);

impl Step for Do {
    fn name(&self) -> String {
        self.0.into()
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
        Ok(stage.settled(app) && (self.2)(app)?)
    }

    /// The other program needs its time.
    fn limit(&self) -> Duration {
        Duration::from_secs(120)
    }
}

fn step(
    name: &'static str,
    begin: impl FnMut(&mut App) -> Result<(), String> + 'static,
    done: impl FnMut(&mut App) -> Result<bool, String> + 'static,
) -> Box<dyn Step> {
    Box::new(Do(name, Box::new(begin), Box::new(done)))
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps = vec![
        tab("nodes", SETTINGS),
        step("node", node, stored),
        step("question", question, asked),
        Box::new(Narrow(1000.0)) as Box<dyn Step>,
        Box::new(Narrow(1600.0)),
        step("answering", answer, answers),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
    ];
    let Some(tools) = std::env::var_os("VIEWER_FLOW_DCMTK").map(PathBuf::from) else {
        println!("no DCMTK is given, so nobody asks");
        return steps;
    };
    let own = tools.clone();
    steps.push(step(
        "searched",
        move |_| {
            find(&own, "ASKER");
            Ok(())
        },
        |_| match said()? {
            None => Ok(false),
            Some((true, text)) if text.matches("(Pending)").count() == 2 => Ok(true),
            Some((_, text)) => Err(format!("not both studies were found: {text}")),
        },
    ));
    let own = tools.clone();
    steps.push(step(
        "stranger",
        move |_| {
            find(&own, "STRANGER");
            Ok(())
        },
        |_| match said()? {
            None => Ok(false),
            Some((false, text)) if !text.contains("(Pending)") => Ok(true),
            Some(_) => Err("a stranger got an answer".into()),
        },
    ));
    for name in ["getscu", "movescu"] {
        let own = tools.clone();
        steps.push(step(
            name,
            move |app| fetch(app, &own, name),
            move |app| fetched(app, name),
        ));
    }
    steps.push(tab("transfers", TRANSFERS));
    steps.push(step("log", |_| Ok(()), logged));
    steps.push(Box::new(Narrow(1000.0)));
    steps.push(Box::new(Narrow(1600.0)));
    steps
}
