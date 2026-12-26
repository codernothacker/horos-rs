//! Steps for answering the searches and retrieves of nodes, and for what can be sent to them.
//! Data: those of the part "pacs", and a study with ROIs.
//!
//! Who asks is DCMTK: `findscu`, `movescu` and `getscu` in the folder that `VIEWER_FLOW_DCMTK`
//! names. Without it only the settings are shown.

use super::base::ShowTab;
use super::browser::Narrow;
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{FeatureTab, Kind, Request};
use crate::pacs::{Desk, QUERY, Reach, SETTINGS, TRANSFERS, conditions::Keep};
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
        QUERY => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, QUERY))),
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

pub(super) fn step(
    name: &'static str,
    begin: impl FnMut(&mut App) -> Result<(), String> + 'static,
    done: impl FnMut(&mut App) -> Result<bool, String> + 'static,
) -> Box<dyn Step> {
    Box::new(Do(name, Box::new(begin), Box::new(done)))
}

/// Nobody listens there: what is sent waits.
const NOBODY: u16 = 21120;
/// Three images, with ROIs of Horos on the first one and of this program on the second.
const REGIONS: &str = "EX-7003";

fn note_is(app: &App, text: &str) -> Result<bool, String> {
    match &desk(app)?.nodes.list_note {
        None => Ok(false),
        Some((said, false)) if said.starts_with(text) => Ok(true),
        Some((said, _)) => Err(said.clone()),
    }
}

/// A list that somebody else has written: one node that is here, one that is new, and one that
/// is none.
fn other_list(app: &App) -> Result<PathBuf, String> {
    let nodes = desk(app)?.common.nodes.iter().map(|n| n.config.clone());
    let mut nodes: Vec<_> = nodes.take(1).collect();
    nodes.push(viewer_pacs::NodeConfig::new(
        "Ward",
        "127.0.0.1",
        NOBODY,
        "WARD",
    ));
    let text = viewer_pacs::write_nodes(&nodes);
    let text = text.replacen("\"nodes\": [", "\"nodes\": [{\"name\": \"Nowhere\"},", 1);
    let path = app.folder().join("ward.json");
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(path)
}

fn open_dialog(
    app: &mut App,
    make: fn(Vec<viewer_library::StudyId>) -> crate::feature::Command,
) -> Result<(), String> {
    let studies = super::pacs::with(app, |_, cx| {
        let library = &cx.services.library;
        let study = super::pacs::study(cx, REGIONS)?;
        let frames = library.series(study).map_err(|e| e.to_string())?;
        let first = frames.iter().find(|s| s.modality == "CT");
        let first = first.ok_or("the images are missing")?;
        let frames = library.frame_entries(first.id).map_err(|e| e.to_string())?;
        let second = frames.get(1).ok_or("an image is missing")?.image;
        let key = library.set_key_image(second, 0, true);
        key.map_err(|e| e.to_string())?;
        Ok(vec![study, super::pacs::study(cx, PATIENT)?])
    })?;
    app.request(Request::To(Kind::Pacs, make(studies)));
    Ok(())
}

fn dialog_ready(app: &mut App) -> Result<bool, String> {
    let dialog = desk(app)?.send.as_ref();
    Ok(dialog.is_some_and(|s| s.found == Some((2, 12)) && s.contents.is_some()))
}

/// The newest job has this many files.
fn waits(app: &mut App, jobs: usize, files: u32) -> Result<bool, String> {
    let d = desk(app)?;
    if let Some(wrong) = d.send.as_ref().and_then(|s| s.wrong.clone()) {
        return Err(wrong);
    }
    if d.send.is_some() || d.transfers.jobs.len() != jobs {
        return Ok(false);
    }
    match d.transfers.jobs.iter().any(|j| j.counts.total() == files) {
        true => Ok(true),
        false => Err("another number of files is sent".into()),
    }
}

/// Where the form of the rule is, after the page has another width.
fn show_rule(app: &mut App) -> Result<(), String> {
    with(app, |d| {
        d.nodes.rules.scroll = true;
        Ok(())
    })
}

fn sending() -> Vec<Box<dyn Step>> {
    use crate::feature::Command;
    vec![
        step(
            "node-settings",
            |app| {
                with(app, |d| {
                    d.nodes.edit(None);
                    let f = &mut d.nodes.form;
                    f.name = "Backup".into();
                    f.host = "127.0.0.1".into();
                    f.port = NOBODY.to_string();
                    f.ae_title = "BACKUP".into();
                    f.send_as = viewer_pacs::SendFormat::Jpeg2000;
                    f.answer = "600".into();
                    f.character_set = Some("ISO_IR 144".into());
                    d.nodes.save(&d.common);
                    Ok(())
                })
            },
            |app| {
                let d = desk(app)?;
                match d.nodes.wrong() {
                    Some(why) => Err(why.into()),
                    None => Ok(d.nodes.more && d.common.nodes.len() == 2),
                }
            },
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "nodes-saved",
            |app| {
                let path = app.folder().join("nodes.json");
                with(app, |d| {
                    d.nodes.write_list(&path, &d.common);
                    Ok(())
                })
            },
            |app| note_is(app, "2 nodes are in the file"),
        ),
        step(
            "nodes-question",
            |app| {
                let path = other_list(app)?;
                with(app, |d| {
                    d.nodes.read_list(&path, &d.common);
                    Ok(())
                })
            },
            |app| {
                let d = desk(app)?;
                match (&d.nodes.list, d.common.nodes.len()) {
                    (_, 3) => Err("a node was added without an answer".into()),
                    (list, _) => Ok(list.is_some()),
                }
            },
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "nodes-added",
            |app| {
                with(app, |d| {
                    d.nodes.add_list(&d.common);
                    Ok(())
                })
            },
            |app| Ok(note_is(app, "1 node is added")? && desk(app)?.common.nodes.len() == 3),
        ),
        step(
            "rule",
            |app| {
                with(app, |d| {
                    let node = d.common.nodes.iter().find(|n| n.config.name == "Backup");
                    let node = node.ok_or("the node is missing")?.id;
                    d.nodes.rules.begin(&d.common);
                    let form = d.nodes.rules.form.as_mut().ok_or("no form")?;
                    form.name = "Backup of CT".into();
                    form.node = Some(node);
                    form.filter.plain.modalities = vec!["CT".into()];
                    form.earlier = Some(viewer_pacs::Earlier::default());
                    Ok(())
                })
            },
            |_| Ok(true),
        ),
        Box::new(Narrow(1000.0)),
        step("rule-1000", show_rule, |_| Ok(true)),
        Box::new(Narrow(1600.0)),
        step("rule-1600", show_rule, |_| Ok(true)),
        step(
            "rule-stored",
            |app| {
                with(app, |d| {
                    let form = d.nodes.rules.form.as_ref().ok_or("no form")?;
                    let config = form.read()?;
                    d.common.change("The rule cannot be stored", move |s| {
                        s.add_rule(&config).map(drop)
                    });
                    d.common.read_rules();
                    d.nodes.rules.form = None;
                    Ok(())
                })
            },
            |app| Ok(desk(app)?.common.rules.len() == 1),
        ),
        step(
            "send",
            |app| open_dialog(app, Command::SendStudies),
            dialog_ready,
        ),
        step(
            "send-key-images",
            |app| {
                with(app, |d| {
                    let node = d.common.nodes.iter().find(|n| n.config.name == "Backup");
                    let dialog = d.send.as_mut().ok_or("the dialog is missing")?;
                    dialog.node = node.map(|n| n.id);
                    dialog.what.key_images = true;
                    dialog.when = crate::pacs::When::Later;
                    Ok(())
                })
            },
            |_| Ok(true),
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "key-images-wait",
            |app| {
                with(app, |d| {
                    let dialog = d.send.as_mut().ok_or("the dialog is missing")?;
                    dialog.send(&d.common);
                    Ok(())
                })
            },
            // The image, its report, and the mask of the brush.
            |app| waits(app, 1, 3),
        ),
        step(
            "rule-by-hand",
            |app| open_dialog(app, Command::ApplyRule),
            dialog_ready,
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "rule-applied",
            |app| {
                with(app, |d| {
                    let dialog = d.send.as_mut().ok_or("the dialog is missing")?;
                    dialog.send(&d.common);
                    Ok(())
                })
            },
            |app| waits(app, 3, 6),
        ),
        step(
            "cancelled",
            |app| {
                with(app, |d| {
                    let jobs: Vec<_> = d.transfers.jobs.iter().map(|j| j.id).collect();
                    for job in jobs {
                        d.transfers.cancel(job, &d.common);
                    }
                    Ok(())
                })
            },
            |app| {
                let mut jobs = desk(app)?.transfers.jobs.iter();
                Ok(jobs.all(|j| j.counts.is_finished()))
            },
        ),
    ]
}

/// This program asks itself: it is a node like any other.
fn own_node(app: &mut App) -> Result<(), String> {
    super::pacs::with(app, |d, cx| {
        let study = super::pacs::study(cx, PATIENT)?;
        let library = &cx.services.library;
        let set = library.set_status(study, viewer_library::StudyStatus::Reviewed);
        set.map_err(|e| e.to_string())?;
        let set = library.set_study_comment(study, "Please look again");
        set.map_err(|e| e.to_string())?;
        let mut node = viewer_pacs::NodeConfig::new("This viewer", "127.0.0.1", PORT, "VIEWER");
        node.for_send = false;
        d.common.add_node(node);
        Ok(())
    })
}

/// Searches there only.
fn search(app: &mut App, change: fn(&mut Desk)) -> Result<(), String> {
    super::pacs::with(app, |d, cx| {
        let own = d.common.nodes.iter().find(|n| n.config.port == PORT);
        let own = own.ok_or("the node is missing")?.id;
        let others = d.common.nodes.iter().filter(|n| n.id != own);
        cx.settings.pacs.nodes_left_out = others.map(|n| n.id.0).collect();
        change(d);
        d.query.search(&d.common, cx, false);
        Ok(())
    })
}

/// Has found one study, and ignored so many conditions.
fn has_found(app: &mut App, ignored: usize) -> Result<bool, String> {
    let d = desk(app)?;
    if let Some(wrong) = d.query.problem() {
        return Err(wrong.into());
    }
    if d.query.is_running() {
        return Ok(false);
    }
    let own = d.common.nodes.iter().find(|n| n.config.port == PORT);
    let ended = own.and_then(|n| d.query.ended(n.id));
    match ended.map(|e| (e.rows, e.unchecked.len())) {
        None => Ok(false),
        Some((1, n)) if n == ignored => Ok(true),
        Some((rows, n)) => Err(format!("{rows} studies, {n} conditions ignored")),
    }
}

/// More conditions of a search, and searches that are kept.
fn searching() -> Vec<Box<dyn Step>> {
    vec![
        step("own-node", own_node, |app| {
            let mut nodes = desk(app)?.common.nodes.iter();
            Ok(nodes.any(|n| n.config.port == PORT))
        }),
        tab("query", QUERY),
        step(
            "more-conditions",
            |app| {
                search(app, |d| {
                    d.query.more = true;
                    d.query.form.comments = "look".into();
                    d.query.form.status = Some(2);
                })
            },
            |app| has_found(app, 0),
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "ignored",
            |app| {
                search(app, |d| {
                    d.query.form.own_key = "PatientAge".into();
                    d.query.form.own_value = "055Y".into();
                })
            },
            |app| {
                let done = has_found(app, 1)?;
                with(app, |d| {
                    let key = d.query.rows.first().map(|r| r.key());
                    d.query.select(key.filter(|_| done));
                    Ok(())
                })?;
                Ok(done)
            },
        ),
        step(
            "keep",
            |app| {
                with(app, |d| {
                    d.query.form.last_days(7);
                    d.query.saved.keep = Some(Keep {
                        name: "Reviewed this week".into(),
                        nodes: true,
                    });
                    Ok(())
                })
            },
            |_| Ok(true),
        ),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        step(
            "saved",
            |app| {
                super::pacs::with(app, |d, cx| {
                    let keep = d.query.saved.keep.take().ok_or("nothing to keep")?;
                    let read = d.query.keep(&keep, &d.common, cx);
                    d.query.form = Default::default();
                    read.then_some(()).ok_or_else(|| "it is not kept".into())
                })
            },
            |app| {
                with(app, |d| {
                    if !d.common.saved.is_empty() && !d.query.saved.opened {
                        (d.query.saved.show, d.query.saved.opened) = (true, true);
                    }
                    Ok(())
                })?;
                let saved = &desk(app)?.query.saved;
                Ok(saved.opened && !saved.show)
            },
        ),
        step(
            "filled-in",
            |app| {
                super::pacs::with(app, |d, cx| {
                    let saved = d.common.saved.first().ok_or("nothing is kept")?.clone();
                    d.query.fill_in(&saved, &d.common, cx);
                    Ok(())
                })
            },
            |app| {
                Ok(desk(app)?
                    .query
                    .form
                    .relative()
                    .is_some_and(|d| d.from == 7))
            },
        ),
    ]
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
    steps.extend(sending());
    let Some(tools) = std::env::var_os("VIEWER_FLOW_DCMTK").map(PathBuf::from) else {
        println!("no DCMTK is given, so nobody asks");
        steps.extend(searching());
        steps.extend(super::guest::steps());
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
    steps.extend(searching());
    steps.extend(super::guest::steps());
    steps
}
