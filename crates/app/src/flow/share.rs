//! Steps for the library of another viewer: found, compared, logged in to, searched and
//! retrieved from. And for links and programs that ask for a study. The data are those of the
//! part "network": what is imported, and the folder beside it for the other viewer, which
//! `VIEWER_FLOW_OTHER` names (`data-archive`).
//!
//! The other viewer is a second library with a web server of its own in this process. Nothing
//! leaves this computer.

use super::base::{Dock, ShowTab, TearOff};
use super::browser::Narrow;
use super::network::Do;
use super::{Stage, Step};
use crate::app::App;
use crate::control::TAB as CONTROL;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::pacs::{Desk, QUERY, RetrieveState, SETTINGS, SHARED};
use crate::web::TAB as WEB;
use eframe::egui;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use viewer_library::{ImportOptions, Library, StudyQuery};
use viewer_pacs::{QueryEnd, Reason, RetrieveEnd, RetrieveMethod};
use viewer_web::{AccountConfig, WebServer, WebSettings, WebState};

const PORT: u16 = 21115;
/// Of our own web server, which is only announced to this computer.
const OWN: u16 = 21116;
const CALLS: u16 = 21117;
const NAME: &str = "Ward 3";
const ACCOUNT: &str = "reading room";
const PASSWORD: &str = "seven quiet lamps";
/// The patient of the study that is fetched.
const PATIENT: &str = "EX-2103";

struct Other {
    server: WebServer,
    folder: PathBuf,
}

/// The other viewer, as long as the steps run.
static OTHER: Mutex<Option<Other>> = Mutex::new(None);
type Started = Result<Other, String>;
static STARTING: Mutex<Option<Receiver<Started>>> = Mutex::new(None);

fn start(folder: &Path, data: PathBuf) -> Started {
    let text = |e: &dyn std::fmt::Display| format!("the other viewer: {e}");
    let library = Library::open(folder.join("library")).map_err(|e| text(&e))?;
    let job = library.import(vec![data], ImportOptions::default());
    job.map_err(|e| text(&e))?.wait();
    let server = WebServer::open(library).map_err(|e| text(&e))?;
    let account = AccountConfig {
        name: ACCOUNT.into(),
        albums: None,
        files: true,
        ..Default::default()
    };
    server
        .add_account(&account, PASSWORD)
        .map_err(|e| text(&e))?;
    let other = Other {
        server,
        folder: folder.into(),
    };
    certificate(&other)?;
    Ok(other)
}

/// Gives the other viewer a new one.
fn certificate(other: &Other) -> Result<(), String> {
    let own = other.folder.join("certificate");
    std::fs::create_dir_all(&own).map_err(|e| e.to_string())?;
    let tls = viewer_web::create_certificate(&own, &[]);
    let settings = WebSettings {
        enabled: true,
        port: PORT,
        tls: Some(tls.map_err(|e| e.to_string())?),
        announce: true,
        shown_as: NAME.into(),
        ..WebSettings::default()
    };
    let set = other.server.set_settings(&settings);
    set.map_err(|e| e.to_string())
}

/// The fingerprint that the other viewer shows on its page.
fn shown() -> Result<Option<String>, String> {
    let other = crate::tasks::lock(&OTHER);
    match other.as_ref().ok_or("no other viewer")?.server.state() {
        WebState::Running { fingerprint, .. } => Ok(fingerprint),
        WebState::Failed(why) => Err(format!("the other viewer: {why}")),
        _ => Ok(None),
    }
}

fn begin(app: &mut App) -> Result<(), String> {
    let data = std::env::var_os("VIEWER_FLOW_OTHER");
    let data = data.map_or_else(|| PathBuf::from("data-archive"), PathBuf::from);
    if !data.is_dir() {
        return Err("the data of the other viewer are missing".into());
    }
    let folder = app.folder().join("other-viewer");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let (sender, answer) = channel();
    *crate::tasks::lock(&STARTING) = Some(answer);
    std::thread::spawn(move || drop(sender.send(start(&folder, data))));
    Ok(())
}

fn begun(_: &mut App) -> Result<bool, String> {
    let mut starting = crate::tasks::lock(&STARTING);
    if let Some(answer) = &*starting {
        let Ok(other) = answer.try_recv() else {
            return Ok(false);
        };
        *starting = None;
        *crate::tasks::lock(&OTHER) = Some(other?);
    }
    drop(starting);
    Ok(shown()?.is_some())
}

fn with(
    app: &mut App,
    work: impl FnOnce(&mut Desk, &mut FeatureContext) -> Result<(), String>,
) -> Result<(), String> {
    let done = app.with_features(|f, cx| {
        let desk = f.pacs.desk.as_mut().ok_or("the PACS service is missing")?;
        work(desk, cx)
    });
    done.ok_or("the library is not open")?
}

fn desk(app: &App) -> Result<&Desk, String> {
    let desk = app.features.pacs.desk.as_ref();
    desk.ok_or_else(|| "the PACS service is missing".into())
}

fn tab(name: &'static str, kind: Kind, number: u32) -> Box<dyn Step> {
    let ask = match (kind, number) {
        (Kind::Web, _) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Web, WEB))),
        (Kind::Control, _) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Control, CONTROL))),
        (_, SETTINGS) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, SETTINGS))),
        (_, QUERY) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, QUERY))),
        _ => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, SHARED))),
    };
    Box::new(ShowTab::new(name, FeatureTab(kind, number), ask))
}

fn find(app: &mut App) -> Result<(), String> {
    with(app, |d, _| {
        d.shared.only_here = true;
        d.shared.find(&d.common);
        Ok(())
    })
}

fn found(app: &mut App) -> Result<bool, String> {
    match &desk(app)?.shared.found {
        None => Ok(false),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(all)) if all.iter().any(|f| f.name == NAME) => Ok(true),
        Some(Ok(all)) => Err(format!("{} libraries, but not the other one", all.len())),
    }
}

fn choose(app: &mut App) -> Result<(), String> {
    with(app, |d, _| {
        let all = d.shared.found.as_ref().and_then(|f| f.as_ref().ok());
        let other = all.and_then(|all| all.iter().find(|f| f.name == NAME));
        let address = other.ok_or("it is gone")?.address.to_string();
        d.shared.choose(NAME, &address, &d.common);
        Ok(())
    })
}

/// The page shows what the other viewer shows.
fn compared(app: &mut App) -> Result<bool, String> {
    let form = desk(app)?.shared.form.as_ref().ok_or("no form")?;
    match &form.check.seen {
        None => Ok(false),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(print)) if Some(crate::pacs::shared::fingerprint(print)) == shown()? => Ok(true),
        Some(Ok(_)) => Err("another fingerprint than on the other side".into()),
    }
}

fn log_in(app: &mut App) -> Result<(), String> {
    with(app, |d, _| {
        let form = d.shared.form.as_mut().ok_or("no form")?;
        if form.read().is_ok() {
            return Err("nobody has compared the fingerprint yet".into());
        }
        form.check.same = true;
        (form.user, form.password) = (ACCOUNT.into(), PASSWORD.into());
        Ok(())
    })
}

fn connect(app: &mut App) -> Result<(), String> {
    with(app, |d, _| {
        d.shared.connect(&d.common);
        Ok(())
    })
}

fn connected(app: &mut App) -> Result<bool, String> {
    let desk = desk(app)?;
    match &desk.shared.wrong {
        Some(why) => Err(why.clone()),
        None => Ok(desk.shared.form.is_none() && desk.common.nodes.len() == 1),
    }
}

fn browse(app: &mut App) -> Result<(), String> {
    let node = desk(app)?.common.nodes.first().ok_or("no node")?.id;
    app.request(Request::To(Kind::Pacs, Command::Browse(node)));
    Ok(())
}

fn end(app: &App) -> Result<Option<QueryEnd>, String> {
    let desk = desk(app)?;
    let node = desk.common.nodes.first().ok_or("no node")?.id;
    let running = desk.query.is_running();
    Ok(desk
        .query
        .ended(node)
        .filter(|_| !running)
        .map(|ended| ended.end))
}

fn browsed(app: &mut App) -> Result<bool, String> {
    match end(app)? {
        None => Ok(false),
        Some(QueryEnd::Complete) if desk(app)?.query.rows.len() == 3 => Ok(true),
        Some(end) => Err(format!("the search ended with {end:?}")),
    }
}

fn fetch(app: &mut App) -> Result<(), String> {
    with(app, |d, cx| {
        let row = d.query.rows.iter().find(|r| r.study.patient_id == PATIENT);
        let key = row.ok_or("a study is missing in the answer")?.key();
        d.query.select(Some(key));
        d.query.fetch(None, false, &d.common, &mut d.retrieves, cx);
        Ok(())
    })
}

fn rows(app: &App) -> Result<Vec<viewer_library::StudyRow>, String> {
    let library = app.library().ok_or("no library")?;
    let rows = library.studies(&StudyQuery::default());
    Ok(rows.map_err(|e| e.to_string())?.rows)
}

fn fetched(app: &mut App) -> Result<bool, String> {
    let Some(last) = desk(app)?.retrieves.list.last().filter(|r| !r.is_running()) else {
        return Ok(false);
    };
    if last.state != RetrieveState::Ended(RetrieveEnd::Complete) {
        return Err(last.text().0);
    }
    let rows = rows(app)?;
    let here = rows.iter().find(|r| r.patient_id == PATIENT);
    match here.map(|r| r.image_count) {
        Some(4) => Ok(true),
        n => Err(format!("{n:?} images instead of 4")),
    }
}

fn other_certificate(app: &mut App) -> Result<(), String> {
    let other = crate::tasks::lock(&OTHER);
    certificate(other.as_ref().ok_or("no other viewer")?)?;
    drop(other);
    app.request(Request::Show(FeatureTab(Kind::Pacs, QUERY)));
    Ok(())
}

/// Searches until the new certificate is there, and that has to be refused.
fn refused(app: &mut App) -> Result<bool, String> {
    match end(app)? {
        Some(QueryEnd::Failed(Reason::CertificateRefused)) => Ok(true),
        Some(QueryEnd::Complete | QueryEnd::Failed(_)) => {
            std::thread::sleep(Duration::from_millis(100));
            browse(app)?;
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn node_form(app: &mut App) -> Result<(), String> {
    with(app, |d, _| {
        d.nodes.edit(None);
        let f = &mut d.nodes.form;
        f.name = "Archive".into();
        f.host = "192.0.2.10".into();
        f.ae_title = "ARCHIVE".into();
        f.retrieve = RetrieveMethod::WadoUri;
        f.web.address = "https://192.0.2.10/wado".into();
        f.web.user = "viewer".into();
        Ok(())
    })
}

// Our own web server

fn announce(app: &mut App) -> Result<(), String> {
    let desk = app.features.web.desk.as_mut();
    let desk = desk.ok_or("the web server is missing")?;
    let (page, link) = (&mut desk.page, &desk.link);
    let form = page.form.as_mut().ok_or("no form")?;
    if form.certificate.is_empty() {
        return Err("no certificate was made".into());
    }
    (form.enabled, form.port, form.announce) = (true, OWN.to_string(), true);
    form.shown_as = "Reading room".into();
    page.save(link, false);
    page.wrong.clone().map_or(Ok(()), Err)
}

fn own_certificate(app: &mut App) -> Result<(), String> {
    let desk = app.features.web.desk.as_mut();
    let desk = desk.ok_or("the web server is missing")?;
    desk.page.make_certificate(&desk.link);
    Ok(())
}

/// Nobody could log in without one, so the server would not begin.
fn own_account(app: &mut App) -> Result<(), String> {
    let desk = app.features.web.desk.as_mut();
    let desk = desk.ok_or("the web server is missing")?;
    desk.page.account = Some(crate::web::AccountForm {
        name: ACCOUNT.into(),
        password: PASSWORD.into(),
        again: PASSWORD.into(),
        files: true,
        ..Default::default()
    });
    desk.page.save_account(&desk.link);
    desk.page.account_wrong.clone().map_or(Ok(()), Err)
}

fn announced(app: &mut App) -> Result<bool, String> {
    let desk = app.features.web.desk.as_ref();
    if let Some(why) = desk.and_then(|d| d.page.wrong.clone()) {
        return Err(why);
    }
    let news = desk.and_then(|d| d.page.news.as_ref()).ok_or("no news")?;
    match news.announced {
        viewer_web::Announced::Failed => Err("it was not announced".into()),
        now => Ok(now == viewer_web::Announced::Yes),
    }
}

// Links and programs

fn control(app: &mut App) -> Result<(), String> {
    let done = app.with_features(|f, cx| {
        let settings = cx.settings.control.clone();
        if settings.links || settings.calls || settings.links_of_horos {
            return Err("it is not off at first".into());
        }
        let form = f.control.page.change(&settings);
        (form.links, form.links_of_horos, form.calls) = (true, true, true);
        form.port = CALLS.to_string();
        f.control.save(cx);
        match &f.control.page.wrong {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    });
    done.ok_or("the library is not open")?
}

fn controlled(app: &mut App) -> Result<bool, String> {
    match &app.features.control.page.runs {
        Some(Ok(_)) => Ok(true),
        Some(Err(why)) => Err(why.clone()),
        None => Ok(false),
    }
}

/// Windows starts the program again with the link, while this one runs.
struct Link(Option<Child>);

impl Step for Link {
    fn name(&self) -> String {
        "link-question".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let rows = rows(app)?;
        let row = rows.iter().find(|r| r.patient_id == PATIENT);
        let number = &row.ok_or("the study is missing")?.accession_number;
        stage.tab = None;
        app.request(Request::ShowStudies);
        let link = format!(
            "dicom-viewer://?methodName=DisplayStudy&PatientID={PATIENT}&AccessionNumber={number}"
        );
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = std::process::Command::new(program)
            .arg("--library")
            .arg(app.folder())
            .args(["--address", &link])
            .spawn();
        self.0 = Some(child.map_err(|e| format!("no second start: {e}"))?);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if let Some(child) = &mut self.0 {
            match child.try_wait().map_err(|e| e.to_string())? {
                None => return Ok(false),
                Some(status) if !status.success() => {
                    return Err(format!("the second start ended with {status}"));
                }
                Some(_) => self.0 = None,
            }
        }
        match &app.features.control.question {
            None => Ok(false),
            Some(Err(_)) => Err("the study was not found".into()),
            Some(Ok(found)) if found.studies.len() == 1 => Ok(true),
            Some(Ok(_)) => Err("more than the one study".into()),
        }
    }
}

/// The user agrees, and the study is there.
struct Agreed;

impl Step for Agreed {
    fn name(&self) -> String {
        "link-shown".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let rows = rows(app)?;
        let row = rows.iter().find(|r| r.patient_id == PATIENT);
        let study = row.ok_or("the study is missing")?.id;
        if app.view_of(study).is_some() {
            return Err("it was shown without an answer".into());
        }
        let answered = app.with_features(|f, cx| f.control.answer(true, cx));
        answered.ok_or("the library is not open")?;
        // It is opened before the next frame; this one goes to the same view.
        stage.view = Some(app.open(study, None).ok_or("the study did not open")?);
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

/// Another program asks for the studies of the other patient.
struct Program(Option<Receiver<Result<String, String>>>);

impl Step for Program {
    fn name(&self) -> String {
        "program-shows-list".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.view = None;
        let token = app.settings_mut().control.token.open();
        let token = token.ok_or("the token cannot be read")?;
        let body = "<?xml version='1.0'?><methodCall>\
                    <methodName>DisplayStudyListByPatientId</methodName><params><param><value>\
                    <struct><member><name>PatientID</name><value><string>EX-2100</string></value>\
                    </member></struct></value></param></params></methodCall>";
        let text = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{CALLS}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: text/xml\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (sender, answer) = channel();
        std::thread::spawn(move || {
            let ask = || {
                let mut stream = std::net::TcpStream::connect(("127.0.0.1", CALLS))?;
                stream.write_all(text.as_bytes())?;
                let mut out = String::new();
                stream.read_to_string(&mut out).map(|_| out)
            };
            sender.send(ask().map_err(|e: std::io::Error| e.to_string()))
        });
        self.0 = Some(answer);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        if let Some(answer) = &self.0 {
            let Ok(answer) = answer.try_recv() else {
                return Ok(false);
            };
            if !answer?.contains("<string>0</string>") {
                return Err("the program got no good answer".into());
            }
            self.0 = None;
        }
        Ok(app.browser.settled() && app.browser.total() == Some(1) && app.pictures_ready())
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let fine = |_: &mut App| Ok(());
    vec![
        tab("shared-empty", Kind::Pacs, SHARED),
        Box::new(Do("other-viewer", begin, begun)),
        Box::new(Do("shared-found", find, found)),
        Box::new(Do("shared-fingerprint", choose, compared)),
        Box::new(Do("shared-login", log_in, |_| Ok(true))),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Narrow(2752.0)),
        Box::new(Do("shared-connected", connect, connected)),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
        tab("query", Kind::Pacs, QUERY),
        Box::new(Do("shared-studies", browse, browsed)),
        Box::new(Do("shared-retrieved", fetch, fetched)),
        Box::new(Do("other-certificate", other_certificate, refused)),
        tab("shared-again", Kind::Pacs, SHARED),
        Box::new(Do("certificate-warning", choose, compared)),
        tab("nodes", Kind::Pacs, SETTINGS),
        Box::new(Do("node-with-wado", node_form, |_| Ok(true))),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        tab("web-server", Kind::Web, WEB),
        Box::new(Do("web-certificate", own_certificate, |app| {
            let page = app.features.web.desk.as_ref().map(|d| &d.page);
            let form = page.and_then(|p| p.form.as_ref());
            Ok(form.is_some_and(|f| !f.certificate.is_empty()))
        })),
        Box::new(Do("web-account", own_account, |app| {
            let page = app.features.web.desk.as_ref().map(|d| &d.page);
            let news = page.and_then(|p| p.news.as_ref());
            Ok(news.is_some_and(|n| n.accounts.len() == 1))
        })),
        Box::new(Do("web-announced", announce, announced)),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        tab("control-off", Kind::Control, CONTROL),
        Box::new(Do("control-on", control, controlled)),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Narrow(2752.0)),
        Box::new(Link(None)),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Agreed),
        Box::new(Program(None)),
        Box::new(Do("end", fine, |_| {
            // Its files are in a folder that is removed.
            drop(crate::tasks::lock(&OTHER).take());
            Ok(true)
        })),
    ]
}
