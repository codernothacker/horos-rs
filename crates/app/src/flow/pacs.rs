//! Steps for PACS. Data: `examples/make_test_data/pacs.rs`.
//!
//! The steps with a node need a DICOM archive on this computer, which has the images of
//! `data-archive`. These variables tell where it is; without the first one they are left out:
//!
//! - `VIEWER_FLOW_ARCHIVE_PORT`: its port. Its AE title is ARCHIVE.
//! - `VIEWER_FLOW_ARCHIVE_AREA`: the folder in which it keeps what it is sent.
//! - `VIEWER_FLOW_ARCHIVE_DATA`: the files that it had from the start.
//! - `VIEWER_FLOW_LISTENER_PORT`: where it finds our listener, with the AE title VIEWER, for
//!   C-MOVE.

use super::base::{Dock, ShowTab, TearOff};
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::{Desk, EXPORT, Purpose, QUERY, Reach, SETTINGS, TRANSFERS, Test};
use crate::timing::Action;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::time::Duration;
use viewer_library::{StudyId, StudyQuery};
use viewer_pacs::{ListenerState, QueryEnd, RetrieveEnd, RetrieveMethod};

type Begin = Box<dyn FnMut(&mut Desk, &mut FeatureContext) -> Result<(), String>>;
type Done = Box<dyn FnMut(&mut Desk, &mut FeatureContext) -> Result<bool, String>>;

/// A step that is one command.
struct Do {
    name: &'static str,
    begin: Begin,
    done: Done,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        with(app, &mut self.begin)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        // In this order, because some steps compare files at the end.
        Ok(stage.settled(app) && with(app, &mut self.done)?)
    }

    /// The archive needs its time.
    fn limit(&self) -> Duration {
        Duration::from_secs(120)
    }
}

pub(super) fn with<R>(
    app: &mut App,
    work: impl FnOnce(&mut Desk, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| {
        let desk = f.pacs.desk.as_mut().ok_or("the PACS service is missing")?;
        work(desk, cx)
    });
    done.ok_or("the library is not open")?
}

fn step(
    name: &'static str,
    begin: impl FnMut(&mut Desk, &mut FeatureContext) -> Result<(), String> + 'static,
    done: impl FnMut(&mut Desk, &mut FeatureContext) -> Result<bool, String> + 'static,
) -> Box<dyn Step> {
    let (begin, done) = (Box::new(begin), Box::new(done));
    Box::new(Do { name, begin, done })
}

/// The study with this Patient ID in the library.
pub(super) fn study(cx: &FeatureContext, patient: &str) -> Result<StudyId, String> {
    let rows = cx.services.library.studies(&StudyQuery::default());
    let rows = rows.map_err(|e| e.to_string())?.rows;
    let row = rows.iter().find(|r| r.patient_id == patient);
    Ok(row.ok_or("a made-up study is missing")?.id)
}

/// Data sets of the DICOM files in a folder, without the headers of the files, which every
/// program writes anew.
fn data_sets(folder: &Path) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(folder).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(data_sets(&path)?);
        } else {
            out.extend(data_set(&path)?);
        }
    }
    Ok(out)
}

fn data_set(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    // File Meta Information Group Length comes first and is always there.
    let Some(length) = bytes.get(140..144).filter(|_| &bytes[128..132] == b"DICM") else {
        return Ok(None);
    };
    let length = u32::from_le_bytes([length[0], length[1], length[2], length[3]]) as usize;
    Ok(bytes.get(144 + length..).map(<[u8]>::to_vec))
}

/// Every image of the study in the library is byte for byte one of `there`.
pub(super) fn same(
    cx: &FeatureContext,
    study: StudyId,
    there: &Path,
    count: usize,
) -> Result<(), String> {
    let there = data_sets(there)?;
    let files = cx.services.library.study_files(study);
    let files = files.map_err(|e| e.to_string())?;
    if files.len() != count {
        return Err(format!("{} files instead of {count}", files.len()));
    }
    for file in files {
        let own = data_set(&file.path)?.ok_or("a file is not DICOM")?;
        if !there.contains(&own) {
            return Err("an image has changed on its way".into());
        }
    }
    println!("   {count} data sets are equal, byte for byte");
    Ok(())
}

struct Archive {
    port: String,
    listener: String,
    area: PathBuf,
    data: PathBuf,
}

impl Archive {
    fn of_environment() -> Option<Self> {
        let of = |name: &str| std::env::var(name).ok();
        Some(Self {
            port: of("VIEWER_FLOW_ARCHIVE_PORT")?,
            listener: of("VIEWER_FLOW_LISTENER_PORT")?,
            area: of("VIEWER_FLOW_ARCHIVE_AREA")?.into(),
            data: of("VIEWER_FLOW_ARCHIVE_DATA")?.into(),
        })
    }
}

fn tab(name: &'static str, ask: fn(&App) -> Result<Request, String>, tab: u32) -> Box<dyn Step> {
    Box::new(ShowTab::new(name, FeatureTab(Kind::Pacs, tab), ask))
}

fn show(tab: u32) -> Result<Request, String> {
    Ok(Request::Show(FeatureTab(Kind::Pacs, tab)))
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps = vec![
        tab("query", |_| show(QUERY), QUERY),
        tab("nodes", |_| show(SETTINGS), SETTINGS),
        listener_question(),
        step(
            "rule-form",
            |d, _| {
                d.nodes.asks = None;
                d.nodes.rules.begin(&d.common);
                Ok(())
            },
            |d, _| Ok(d.nodes.rules.form.is_some()),
        ),
    ];
    match Archive::of_environment() {
        Some(archive) => with_archive(&mut steps, &archive),
        None => println!("no archive is given, so nothing is queried or sent"),
    }
    steps.push(tab("transfers", |_| show(TRANSFERS), TRANSFERS));
    steps.push(Box::new(TearOff(1)));
    steps.push(Box::new(Dock(1)));
    copies(&mut steps);
    steps
}

/// Asks, and is not answered.
fn listener_question() -> Box<dyn Step> {
    step(
        "listener-question",
        |d, _| {
            if d.common.listener != ListenerState::Off {
                return Err("the listener is not off".into());
            }
            let form = d.nodes.listener.as_mut().ok_or("no settings")?;
            form.enabled = true;
            form.reach = Reach::Everywhere;
            d.nodes.save_listener(&d.common, false);
            Ok(())
        },
        |d, _| {
            if d.common.settings.listener.enabled {
                return Err("the listener is on without an answer".into());
            }
            Ok(d.nodes.asks.is_some())
        },
    )
}

fn with_archive(steps: &mut Vec<Box<dyn Step>>, archive: &Archive) {
    let port = archive.listener.clone();
    steps.push(step(
        "listener",
        move |d, _| {
            let form = d.nodes.listener.as_mut().ok_or("no settings")?;
            form.reach = Reach::Here;
            form.port = port.clone();
            d.nodes.save_listener(&d.common, false);
            Ok(())
        },
        |d, _| match d.common.listener {
            ListenerState::Running { exposed: true, .. } => Err("it is open to others".into()),
            ListenerState::Failed(why) => Err(why.to_string()),
            ListenerState::Running { .. } => Ok(true),
            _ => Ok(false),
        },
    ));
    let port = archive.port.clone();
    steps.push(step(
        "node-test",
        move |d, _| {
            let form = &mut d.nodes.form;
            form.name = "Archive".into();
            form.host = "127.0.0.1".into();
            form.port = port.clone();
            form.ae_title = "ARCHIVE".into();
            form.retrieve = RetrieveMethod::Get;
            d.nodes.try_connection(&d.common);
            Ok(())
        },
        |d, _| match d.nodes.test {
            Test::Done(Err(why)) => Err(why.to_string()),
            test => Ok(test == Test::Done(Ok(()))),
        },
    ));
    steps.push(save_node("node", RetrieveMethod::Get));

    steps.push(tab("query-tab", |_| show(QUERY), QUERY));
    steps.push(step(
        "query-everything",
        |d, cx| {
            d.query.search(&d.common, cx, false);
            Ok(())
        },
        |d, _| Ok(d.query.asks),
    ));
    steps.push(step(
        "query-rows",
        |d, cx| {
            d.query.search(&d.common, cx, true);
            Ok(())
        },
        |d, _| rows(d, 3),
    ));
    steps.push(step(
        "query-series",
        |d, _| {
            select(d, "EX-2010")?;
            d.query.show_series(&d.common);
            Ok(())
        },
        |d, _| match (d.query.is_running(), d.query.series.len()) {
            (true, _) => Ok(false),
            (_, 2) => Ok(true),
            (_, n) => Err(format!("{n} series instead of 2")),
        },
    ));
    steps.push(fetch("retrieve-get", "EX-2010", true, 12, &archive.data));
    steps.push(Box::new(Opened("EX-2010")));

    // The same with C-MOVE, which needs our listener.
    steps.push(tab("nodes-again", |_| show(SETTINGS), SETTINGS));
    steps.push(save_node("node-with-move", RetrieveMethod::Move));
    steps.push(tab("query-again", |_| show(QUERY), QUERY));
    steps.push(fetch("retrieve-move", "EX-2011", false, 5, &archive.data));

    // There and back.
    steps.push(Box::new(SendDialog));
    let area = archive.area.clone();
    steps.push(step(
        "sent",
        |d, _| {
            let dialog = d.send.as_mut().ok_or("no dialog")?;
            dialog.send(&d.common);
            Ok(())
        },
        move |d, cx| {
            let Some(job) = d.transfers.jobs.first() else {
                return Ok(false);
            };
            if let Some(why) = job.problem {
                return Err(why.to_string());
            }
            if !job.counts.is_complete() {
                return Ok(false);
            }
            same(cx, study(cx, "EX-2000")?, &area, 6)?;
            Ok(true)
        },
    ));
    steps.push(tab("query-back", |_| show(QUERY), QUERY));
    steps.push(step(
        "query-sent",
        |d, cx| {
            d.query.form.id = "EX-2000".into();
            d.query.search(&d.common, cx, false);
            Ok(())
        },
        |d, _| {
            let found = rows(d, 1)?;
            let marked = d.query.rows.iter().all(|r| r.study.local.is_some());
            match found && !marked {
                true => Err("the study is not marked as being here".into()),
                false => Ok(found),
            }
        },
    ));
    // All studies of one patient, after a question for the node.
    steps.push(step(
        "patient-question",
        |_, cx| {
            let study = study(cx, "EX-2010")?;
            let row = cx
                .services
                .library
                .study(study)
                .map_err(|e| e.to_string())?;
            let row = row.ok_or("the study is gone")?;
            let patient = viewer_pacs::PatientKey {
                name: row.patient_name,
                id: row.patient_id,
                birth_date: row.patient_birth_date,
            };
            let command = Command::QueryPatient(patient);
            cx.services.ask(Request::To(Kind::Pacs, command));
            Ok(())
        },
        |d, _| match d.query.asks_patient {
            true if !d.query.rows.is_empty() => Err("it did not wait for the answer".into()),
            asks => Ok(asks),
        },
    ));
    steps.push(step(
        "patient-studies",
        |d, cx| {
            d.query.ask_for_patient(&d.common, cx);
            Ok(())
        },
        |d, _| {
            if d.query.is_running() {
                return Ok(false);
            }
            let same =
                |r: &crate::pacs::QueryRow| r.study.patient_id == "EX-2010" && r.doubts.is_empty();
            match !d.query.rows.is_empty() && d.query.rows.iter().all(same) {
                true => Ok(true),
                false => Err("not only the studies of the patient".into()),
            }
        },
    ));
    steps.push(step(
        "query-all-again",
        |d, cx| {
            d.query.form = Default::default();
            d.query.search(&d.common, cx, true);
            Ok(())
        },
        |d, _| Ok(!d.query.is_running() && d.query.rows.len() > 1),
    ));
    steps.push(step(
        "retrieve-several",
        |d, _| {
            d.query.select_all();
            d.query.fetch_selected(&d.common, &mut d.retrieves, true);
            Ok(())
        },
        |d, _| {
            let ended = d.retrieves.list.iter().all(|r| !r.is_running());
            let here = d.query.rows.iter().all(|r| r.study.local.is_some());
            Ok(ended && here)
        },
    ));
}

fn rows(d: &Desk, wanted: usize) -> Result<bool, String> {
    if let Some(why) = d.query.problem() {
        return Err(why.into());
    }
    match (d.query.is_running(), d.query.rows.len()) {
        (true, _) => Ok(false),
        (_, n) if n != wanted => Err(format!("{n} studies instead of {wanted}")),
        _ => {
            let ended = d.common.nodes.first().and_then(|n| d.query.ended(n.id));
            match ended.map(|e| e.end) {
                Some(QueryEnd::Complete) => Ok(true),
                other => Err(format!("the search ended with {other:?}")),
            }
        }
    }
}

fn save_node(name: &'static str, retrieve: RetrieveMethod) -> Box<dyn Step> {
    step(
        name,
        move |d, _| {
            d.nodes.form.retrieve = retrieve;
            d.nodes.save(&d.common);
            Ok(())
        },
        move |d, _| {
            if let Some(why) = d.nodes.wrong() {
                return Err(why.into());
            }
            let stored = d.common.nodes.first();
            Ok(stored.is_some_and(|n| n.config.retrieve == retrieve) && d.nodes.settled())
        },
    )
}

fn select(d: &mut Desk, patient: &str) -> Result<(), String> {
    let row = d.query.rows.iter().find(|r| r.study.patient_id == patient);
    let key = row.ok_or("a study is missing in the answer")?.key();
    d.query.select(Some(key));
    Ok(())
}

/// Retrieves a study and compares it with what the archive was given.
fn fetch(
    name: &'static str,
    patient: &'static str,
    open: bool,
    count: usize,
    data: &Path,
) -> Box<dyn Step> {
    let data = data.to_owned();
    step(
        name,
        move |d, cx| {
            select(d, patient)?;
            d.query.fetch(None, open, &d.common, &mut d.retrieves, cx);
            Ok(())
        },
        move |d, cx| {
            let Some(last) = d.retrieves.list.last().filter(|r| !r.is_running()) else {
                return Ok(false);
            };
            if last.state != crate::pacs::RetrieveState::Ended(RetrieveEnd::Complete) {
                return Err(last.text().0);
            }
            same(cx, study(cx, patient)?, &data, count)?;
            Ok(true)
        },
    )
}

/// The study that was fetched to be opened is on screen.
struct Opened(&'static str);

impl Step for Opened {
    fn name(&self) -> String {
        "opened".into()
    }

    fn action(&self) -> Option<Action> {
        Some(Action::Open)
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = with(app, |_, cx| study(cx, self.0))?;
        stage.tab = None;
        // Goes to the view that is there.
        stage.view = Some(app.open(study, None).ok_or("the study did not open")?);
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

    fn check(
        &mut self,
        stage: &mut Stage,
        _: &mut App,
        _: &[super::Picture],
    ) -> Result<(), String> {
        stage.view = None;
        Ok(())
    }
}

struct SendDialog;

impl Step for SendDialog {
    fn name(&self) -> String {
        "send-dialog".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = with(app, |_, cx| study(cx, "EX-2000"))?;
        app.request(Request::To(Kind::Pacs, Command::SendStudies(vec![study])));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        with(app, |d, _| {
            let ready = |s: &crate::pacs::Send| s.found == Some((1, 6)) && s.node.is_some();
            Ok(d.send.as_ref().is_some_and(ready))
        })
    }
}

fn copies(steps: &mut Vec<Box<dyn Step>>) {
    let folder = std::env::temp_dir().join(format!("viewer-flow-{}", std::process::id()));
    steps.push(tab("copies", |_| show(EXPORT), EXPORT));
    let target = folder.clone();
    steps.push(step(
        "copies-choices",
        move |d, cx| {
            std::fs::create_dir(&target).map_err(|e| e.to_string())?;
            d.export
                .choose(vec![study(cx, "EX-2000")?, study(cx, "EX-2001")?]);
            d.export.picked(Purpose::ExportFolder, &target);
            d.export.names.own = true;
            Ok(())
        },
        |d, _| {
            let known = d.export.names.patients.len() == 2;
            if known {
                d.export.names.number_them();
            }
            Ok(known && d.export.outcome.is_none())
        },
    ));
    steps.push(step(
        "copies-to-look-at",
        |d, cx| {
            d.export.start(&d.common, cx);
            Ok(())
        },
        |d, _| {
            if let Some(why) = &d.export.wrong {
                return Err(why.clone());
            }
            let Some(outcome) = &d.export.outcome else {
                return Ok(false);
            };
            let is = (outcome.written, outcome.total, outcome.items.len());
            if is != (7, 8, 2) || d.export.may_finish() {
                return Err(format!("copied, all, to look at: {is:?}"));
            }
            Ok(true)
        },
    ));
    steps.push(step(
        "copies-finished",
        |d, cx| {
            d.export.looked = true;
            d.export.finish(&d.common, cx);
            Ok(())
        },
        move |d, _| {
            if let Some(why) = &d.export.wrong {
                return Err(why.clone());
            }
            let finished = d.export.finished.is_some();
            if finished {
                // Only what this program has just made.
                let _ = std::fs::remove_dir_all(&folder);
            }
            Ok(finished)
        },
    ));
}
