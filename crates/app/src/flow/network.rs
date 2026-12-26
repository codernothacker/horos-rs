//! Steps for what works over the network beside querying by hand: searches that repeat, studies
//! on other nodes, the web server and e-mail. Data: `examples/make_test_data/network.rs`.
//!
//! It needs the archive of `ci/pacs.ps1`, and a browser for the pictures of the web pages:
//!
//! - `VIEWER_FLOW_ARCHIVE_PORT`: see `pacs.rs`.
//! - `VIEWER_FLOW_WEB`: a program that is called with an address, a name and a password while
//!   the web server runs. The step fails when it does.
//! - `VIEWER_FLOW_MAIL`: the file in which the made-up mail program writes what it was given.

use super::base::{Dock, ShowTab, TearOff};
use super::browser::{Do as InList, Narrow, idle};
use super::{Stage, Step};
use crate::app::App;
use crate::browser::View;
use crate::feature::{FeatureTab, Kind, Request};
use crate::mail::{self, mapi::Outcome};
use crate::pacs::{AUTO, SETTINGS};
use crate::web::{Form, TAB as WEB};
use eframe::egui;
use std::process::{Child, Command};
use std::time::Duration;
use viewer_library::StudyQuery;
use viewer_pacs::{Found, NodeConfig};
use viewer_web::WebState;

/// Of an account that lives as long as the test.
const NAME: &str = "ward";
const PASSWORD: &str = "seven quiet lamps";
const PORT: u16 = 21114;

pub type Begin = fn(&mut App) -> Result<(), String>;
pub type Done = fn(&mut App) -> Result<bool, String>;

/// A step that is one command.
pub struct Do(pub &'static str, pub Begin, pub Done);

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

    fn limit(&self) -> Duration {
        Duration::from_secs(120)
    }
}

fn desk(app: &App) -> Result<&crate::pacs::Desk, String> {
    let desk = app.features.pacs.desk.as_ref();
    desk.ok_or_else(|| "the PACS service is missing".into())
}

fn tab(name: &'static str, kind: Kind, number: u32) -> Box<dyn Step> {
    let ask = match (kind, number) {
        (Kind::Web, _) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Web, WEB))),
        (_, SETTINGS) => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, SETTINGS))),
        _ => |_: &App| Ok(Request::Show(FeatureTab(Kind::Pacs, AUTO))),
    };
    Box::new(ShowTab::new(name, FeatureTab(kind, number), ask))
}

/// The start screen again, which belongs to no tab.
struct Patients(&'static str);

impl Step for Patients {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        stage.tab = None;
        app.settings_mut().browser.view = View::Patients;
        app.request(Request::ShowStudies);
        let study = app.browser.row(0).ok_or("no study")?.id;
        app.browser.select(0, study);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        let asked = desk(app)?.on_demand.settled();
        Ok(asked && idle(app)?.is_some() && app.browser.page_row().is_some())
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let Ok(port) = std::env::var("VIEWER_FLOW_ARCHIVE_PORT") else {
        println!("no archive is given, so only the pages are shown");
        return vec![
            tab("auto-empty", Kind::Pacs, AUTO),
            tab("web-off", Kind::Web, WEB),
        ];
    };
    let port: u16 = port.parse().unwrap_or_default();
    let mut steps: Vec<Box<dyn Step>> = vec![
        tab("auto-empty", Kind::Pacs, AUTO),
        Box::new(AddNode(port)),
        Box::new(Do("auto-form", auto_form, |app| {
            Ok(desk(app)?.auto.form.is_some())
        })),
        Box::new(Do("auto-listed", save_search, |app| {
            found(app, Found::Listed)
        })),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Narrow(2752.0)),
        // The archive has one more study of the patient, and one that may be of somebody else.
        Box::new(Patients("before-on-demand")),
        tab("on-demand-choice", Kind::Pacs, SETTINGS),
        Box::new(Do("on-demand-chosen", choose_node, |app| {
            Ok(!app.settings_mut().pacs.on_demand.is_empty())
        })),
        Box::new(Patients("on-demand")),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Doubtful),
        Box::new(InList("on-demand-table", table, idle)),
        Box::new(Do("on-demand-opened", fetch, fetched)),
    ];
    steps.extend([
        tab("auto-again", Kind::Pacs, AUTO),
        Box::new(Do("auto-retrieved", retrieve_all, all_here)) as Box<dyn Step>,
        Box::new(Do("another-patient", doubt, |app| {
            Ok(desk(app)?.doubt.is_some())
        })),
        Box::new(Narrow(1000.0)),
        Box::new(Narrow(1600.0)),
        Box::new(Do("another-patient-closed", no_doubt, |app| {
            Ok(desk(app)?.doubt.is_none())
        })),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
        tab("web-off", Kind::Web, WEB),
        Box::new(Do("web-account", account, |app| {
            Ok(web(app)?
                .news
                .as_ref()
                .is_some_and(|n| n.accounts.len() == 1))
        })),
        Box::new(Do(
            "web-on",
            |app| switch(app, false, false),
            |app| running(app, false),
        )),
        Box::new(Browser::new(
            "web-pages",
            "VIEWER_FLOW_WEB",
            [NAME, PASSWORD],
        )),
        Box::new(Do("web-certificate", certificate, |app| {
            let form = web(app)?.form.as_ref();
            Ok(form.is_some_and(|f| !f.certificate.is_empty()))
        })),
        Box::new(Do(
            "web-question",
            |app| switch(app, true, false),
            |app| match (web(app)?.asks, running(app, false)?) {
                (true, true) => Ok(true),
                (_, false) => Err("it has changed without an answer".into()),
                _ => Ok(false),
            },
        )),
        Box::new(Narrow(1600.0)),
        Box::new(Narrow(2752.0)),
        Box::new(Narrow(1000.0)),
        Box::new(Do(
            "web-encrypted",
            |app| switch(app, false, false),
            encrypted,
        )),
        Box::new(Browser::new(
            "web-pages-encrypted",
            "VIEWER_FLOW_WEB",
            [NAME, PASSWORD],
        )),
        Box::new(Do(
            "web-log",
            |_| Ok(()),
            |app| Ok(web(app)?.news.as_ref().is_some_and(|n| n.access.len() > 2)),
        )),
        Box::new(Do("web-off-again", off, |app| {
            let news = web(app)?.news.as_ref();
            Ok(news.is_some_and(|n| n.state == WebState::Off))
        })),
        Box::new(Mail("mail")),
        Box::new(Do("mail-files", mail_files, |app| {
            Ok(mail_page(app)?.prepared.is_some())
        })),
        Box::new(Do("mail-open", mail_open, mail_opened)),
        Box::new(Do("mail-identified", mail_identified, |app| {
            Ok(mail_page(app)?.prepared.is_some())
        })),
        Box::new(Do("mail-question", mail_open, |app| {
            match mail_page(app)?.outcome {
                Some(_) => Err("patient data were given away without an answer".into()),
                None => Ok(mail_page(app)?.asks),
            }
        })),
        Box::new(TearOff(1)),
        Box::new(Dock(1)),
        Box::new(Narrow(1600.0)),
        Box::new(Narrow(2752.0)),
    ]);
    steps
}

struct AddNode(u16);

impl Step for AddNode {
    fn name(&self) -> String {
        "node".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let config = NodeConfig::new("Archive", "127.0.0.1", self.0, "ARCHIVE");
        app.features
            .pacs
            .desk
            .as_mut()
            .ok_or("the PACS service is missing")?
            .common
            .add_node(config);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(desk(app)?.common.nodes.len() == 1)
    }
}

fn auto(
    app: &mut App,
    work: impl FnOnce(&mut crate::pacs::Desk) -> Result<(), String>,
) -> Result<(), String> {
    let desk = app.features.pacs.desk.as_mut();
    work(desk.ok_or("the PACS service is missing")?)
}

fn auto_form(app: &mut App) -> Result<(), String> {
    auto(app, |d| {
        d.auto.begin(&d.common);
        let form = d.auto.form.as_mut().ok_or("no form")?;
        if form.enabled || form.retrieve || form.nodes.len() != 1 {
            return Err("a new search is not as careful as it should be".into());
        }
        form.name = "All CT and MR".into();
        form.days = None;
        form.search.modalities = "CT, MR".into();
        form.enabled = true;
        Ok(())
    })
}

fn save_search(app: &mut App) -> Result<(), String> {
    auto(app, |d| {
        d.auto.save(&d.common);
        match d.auto.wrong() {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    })
}

/// The search has run, and all three studies are in this state.
fn found(app: &mut App, state: Found) -> Result<bool, String> {
    let desk = desk(app)?;
    let Some(search) = desk.auto.all.first() else {
        return Ok(false);
    };
    if let Some(node) = search.state.nodes.iter().find(|n| n.failures > 0) {
        return Err(format!("the archive did not answer: {:?}", node.answer));
    }
    if search.state.last.is_none() {
        // It begins by itself, but a while after the program has started.
        if !search.state.running {
            desk.auto.run_now(&desk.common);
        }
        return Ok(false);
    }
    let found = &search.state.found;
    Ok(!search.state.running && found.len() == 3 && found.iter().all(|f| f.state == state))
}

fn choose_node(app: &mut App) -> Result<(), String> {
    let node = desk(app)?.common.nodes.first().ok_or("no node")?.id;
    app.settings_mut().pacs.on_demand = vec![node.0];
    Ok(())
}

fn table(app: &mut App) -> Result<(), String> {
    app.settings_mut().browser.view = View::Table;
    app.settings_mut().browser.panes.show_history = true;
    Ok(())
}

/// The panel about the study that may be of another patient, opened with the mouse.
struct Doubtful;

impl Step for Doubtful {
    fn name(&self) -> String {
        "on-demand-doubtful".into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, ctx: &egui::Context) -> Result<(), String> {
        let distant = app.features.pacs.distant().0;
        let [sure, doubtful] = &distant[..] else {
            return Err(format!(
                "{} studies on other nodes instead of 2",
                distant.len()
            ));
        };
        if !sure.doubts.is_empty() || doubtful.doubts != ["another birth date"] {
            return Err("the doubts are not the right ones".into());
        }
        crate::pacs::distant::show(ctx, doubtful, egui::pos2(60.0, 330.0));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(idle(app)?.is_some())
    }
}

fn fetch(app: &mut App) -> Result<(), String> {
    let distant = app.features.pacs.distant().0;
    let uid = distant.first().ok_or("no study")?.uid.clone();
    let command = crate::feature::Command::FetchDistant(uid);
    app.request(Request::To(Kind::Pacs, command));
    Ok(())
}

/// It is here, and joined with the patient, as all of the data are the same.
fn fetched(app: &mut App) -> Result<bool, String> {
    let desk = desk(app)?;
    let Some(last) = desk.retrieves.list.last().filter(|r| !r.is_running()) else {
        return Ok(false);
    };
    if last.text().1 {
        return Err(last.text().0);
    }
    let library = app.library().ok_or("no library")?;
    let rows = library.studies(&StudyQuery::default());
    let rows = rows.map_err(|e| e.to_string())?.rows;
    let row = rows.iter().find(|r| r.study_date == "20240115");
    let Some(row) = row else {
        return Ok(false);
    };
    let own = library.studies_of_patient(row.id);
    if own.map_err(|e| e.to_string())?.len() != 2 {
        return Err("the study is not with those of its patient".into());
    }
    let shown = app.view_of(row.id).is_some();
    Ok(shown && app.features.pacs.distant().0.len() < 2)
}

fn retrieve_all(app: &mut App) -> Result<(), String> {
    auto(app, |d| {
        let mut search = d.auto.all.first().ok_or("no search")?.clone();
        search.config.retrieve = true;
        let id = search.id;
        d.common.change("", move |s| {
            s.update_auto(id, &search.config)?;
            s.run_auto_now(id)
        });
        Ok(())
    })
}

/// As if the node had another birth date for a study that is here: that is asked about.
fn doubt(app: &mut App) -> Result<(), String> {
    auto(app, |d| {
        let search = d.auto.all.first().ok_or("no search")?;
        let found = search.state.found.first().ok_or("no study")?;
        let mut who = viewer_pacs::PatientKey::of(&found.study);
        who.birth_date = "19620304".into();
        if who.birth_date == found.study.patient_birth_date {
            return Err("it is the same birth date".into());
        }
        let what = viewer_pacs::RetrieveRequest {
            study_instance_uid: found.study.study_instance_uid.clone(),
            series_instance_uid: None,
            expected: None,
            patient: Some(who),
        };
        d.common.open_local(what, found.node);
        Ok(())
    })
}

fn no_doubt(app: &mut App) -> Result<(), String> {
    auto(app, |d| {
        d.doubt = None;
        Ok(())
    })
}

fn all_here(app: &mut App) -> Result<bool, String> {
    if let Some(search) = desk(app)?.auto.all.first() {
        for f in &search.state.found {
            if let Found::Failed { reason, .. } = f.state {
                return Err(reason.to_string());
            }
        }
    }
    let library = app.library().ok_or("no library")?;
    let rows = library.studies(&StudyQuery::default());
    // And the page says so too.
    Ok(rows.map_err(|e| e.to_string())?.rows.len() == 4 && found(app, Found::Here)?)
}

// The web server

pub(super) fn web(app: &App) -> Result<&crate::web::Page, String> {
    let desk = app.features.web.desk.as_ref();
    Ok(&desk.ok_or("the web server is missing")?.page)
}

pub(super) fn with_web(
    app: &mut App,
    work: impl FnOnce(&mut crate::web::Page, &crate::web::Link) -> Result<(), String>,
) -> Result<(), String> {
    let desk = app.features.web.desk.as_mut();
    let desk = desk.ok_or("the web server is missing")?;
    work(&mut desk.page, &desk.link)
}

fn account(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        let news = page.news.as_ref().ok_or("nothing is known")?;
        if news.state != WebState::Off || !news.accounts.is_empty() {
            return Err("the web server is not off and empty at first".into());
        }
        page.account = Some(crate::web::AccountForm {
            name: NAME.into(),
            password: PASSWORD.into(),
            again: PASSWORD.into(),
            files: true,
            ..Default::default()
        });
        page.save_account(link);
        page.account_wrong.clone().map_or(Ok(()), Err)
    })
}

fn switch(app: &mut App, others: bool, sure: bool) -> Result<(), String> {
    with_web(app, |page, link| {
        let form: &mut Form = page.form.as_mut().ok_or("no form")?;
        (form.enabled, form.others, form.port) = (true, others, PORT.to_string());
        page.save(link, sure);
        page.wrong.clone().map_or(Ok(()), Err)
    })
}

fn off(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        page.form.as_mut().ok_or("no form")?.enabled = false;
        page.save(link, false);
        Ok(())
    })
}

fn certificate(app: &mut App) -> Result<(), String> {
    with_web(app, |page, link| {
        page.make_certificate(link);
        Ok(())
    })
}

fn state(app: &App) -> Result<Option<(bool, bool)>, String> {
    let news = web(app)?.news.as_ref();
    match news.map(|n| &n.state) {
        Some(WebState::Failed(why)) => Err((*why).into()),
        Some(WebState::Running {
            others,
            fingerprint,
            ..
        }) => Ok(Some((*others, fingerprint.is_some()))),
        _ => Ok(None),
    }
}

fn running(app: &mut App, tls: bool) -> Result<bool, String> {
    match state(app)? {
        Some((true, _)) => Err("it is open to others".into()),
        now => Ok(now == Some((false, tls))),
    }
}

fn encrypted(app: &mut App) -> Result<bool, String> {
    running(app, true)
}

/// Has the pages looked at by a real browser, while this program goes on.
pub(super) struct Browser {
    name: &'static str,
    /// The variable that names the script.
    script: &'static str,
    login: [&'static str; 2],
    child: Option<Child>,
}

impl Browser {
    pub fn new(name: &'static str, script: &'static str, login: [&'static str; 2]) -> Self {
        Self {
            name,
            script,
            login,
            child: None,
        }
    }
}

impl Step for Browser {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let Ok(program) = std::env::var(self.script) else {
            stage.note = Some("no browser is given".into());
            return Ok(());
        };
        let news = web(app)?.news.as_ref().ok_or("nothing is known")?;
        let address = crate::web::addresses(news).into_iter().next();
        let child = Command::new("python")
            .arg(program)
            .arg(address.ok_or("no address")?)
            .args(self.login)
            .arg(stage.dir.join(self.name))
            .spawn();
        self.child = Some(child.map_err(|e| format!("the browser: {}", e.kind()))?);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        let Some(child) = &mut self.child else {
            return Ok(true);
        };
        match child.try_wait().map_err(|e| e.to_string())? {
            None => Ok(false),
            Some(status) if status.success() => Ok(true),
            Some(_) => Err("the browser did not see what it should".into()),
        }
    }

    fn limit(&self) -> Duration {
        Duration::from_secs(240)
    }
}

// E-mail

struct Mail(&'static str);

impl Step for Mail {
    fn name(&self) -> String {
        self.0.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let study = app.browser.row(0).ok_or("no study")?.id;
        stage.tab = Some(FeatureTab(Kind::Mail, 1));
        app.request(mail::ask(vec![study], None));
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(mail_page(app).is_ok() && stage.settled(app))
    }
}

fn mail_page(app: &App) -> Result<&mail::MailPage, String> {
    let page = app.features.mail.pages.get(&1);
    page.ok_or_else(|| "there is no page for e-mail".into())
}

fn with_mail(
    app: &mut App,
    work: impl FnOnce(&mut mail::MailPage, &crate::feature::FeatureContext),
) -> Result<(), String> {
    let done = app.with_features(|f, cx| {
        let page = f.mail.pages.get_mut(&1).ok_or("no page")?;
        work(page, cx);
        Ok(())
    });
    done.ok_or("the library is not open")?
}

fn mail_files(app: &mut App) -> Result<(), String> {
    with_mail(app, |page, cx| {
        let library = cx.services.library.clone();
        page.prepare(&library, cx);
    })
}

fn mail_identified(app: &mut App) -> Result<(), String> {
    with_mail(app, |page, cx| {
        let library = cx.services.library.clone();
        page.identified = true;
        page.prepare(&library, cx);
    })
}

fn mail_open(app: &mut App) -> Result<(), String> {
    with_mail(app, |page, cx| page.open(false, cx))
}

/// The made-up mail program has the subject, the text and a file that is there.
fn mail_opened(app: &mut App) -> Result<bool, String> {
    let Some(outcome) = mail_page(app)?.outcome else {
        return Ok(false);
    };
    let Ok(log) = std::env::var("VIEWER_FLOW_MAIL") else {
        return Ok(true);
    };
    if outcome != Outcome::Handed {
        return Err(outcome.text());
    }
    let text = std::fs::read_to_string(log).map_err(|e| format!("the mail: {}", e.kind()))?;
    for wanted in [
        "subject: Medical images",
        "dialog: true",
        "files: 1",
        "DICOM study.zip",
    ] {
        if !text.contains(wanted) {
            return Err(format!("the mail program did not get: {wanted}"));
        }
    }
    Ok(true)
}
