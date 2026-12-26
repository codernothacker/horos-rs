//! Links and other programs that ask for a study to be shown, as the URL commands and the
//! XML-RPC interface of Horos.
//!
//! What they can say is in `viewer-control`: nothing but showing something. Both ways are off
//! until the user switches them on. A link can come from any web page, so the user is asked
//! before anything is shown. A program needs the token that the user has given to it.

mod page;
#[cfg(test)]
mod tests;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::Post;
use eframe::egui::Ui;
use page::{Page, ask};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use viewer_control::links::{self, Owner};
use viewer_control::{Answer as Done, Asked, NotDone, Order, SCHEMES, Server};
use viewer_library::{Library, SeriesId, StudyFilter, StudyId, StudyQuery, StudyRow};
use viewer_pacs::Secret;

/// The only tab.
pub const TAB: u32 = 1;
/// Studies of one patient that are looked through for a series.
const MOST: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Our own links.
    pub links: bool,
    /// Those that were made for Horos and OsiriX.
    pub links_of_horos: bool,
    /// Programs on this computer.
    pub calls: bool,
    pub port: u16,
    /// What they have to know.
    pub token: Secret,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            links: false,
            links_of_horos: false,
            calls: false,
            port: 8080,
            token: Secret::default(),
        }
    }
}

/// What fits an order.
pub struct Match {
    /// Those that were asked for, as their files are.
    pub studies: Vec<StudyRow>,
    show: Show,
}

#[derive(Clone, Debug)]
enum Show {
    Study(StudyId, Option<SeriesId>),
    List(Vec<StudyId>),
}

impl Match {
    fn show(&self, cx: &FeatureContext) {
        cx.services.ask(match self.show.clone() {
            Show::Study(study, series) => Request::OpenStudy(study, series),
            Show::List(studies) => Request::ShowOnly(studies),
        });
    }

    /// Nobody was asked before, so the user is told. Without the name of the patient.
    fn notice(&self) -> &'static str {
        match self.show {
            Show::Study(..) => "Another program on this computer has opened a study here.",
            Show::List(_) => "Another program on this computer has chosen the studies in the list.",
        }
    }

    fn answer(&self) -> Done {
        let uids = self.studies.iter();
        Done {
            studies: uids.filter_map(|s| s.study_instance_uid.clone()).collect(),
        }
    }
}

/// Names are the same when only the case and empty parts at the end differ.
fn same_name(a: &str, b: &str) -> bool {
    let plain = |t: &str| t.trim_end_matches(['^', ' ']).to_lowercase();
    plain(a) == plain(b)
}

/// Looks for what an order means. Every value has to be the same, not only alike: another study
/// than the one that was meant must not be shown.
pub fn find(library: &Library, order: &Order) -> Result<Match, NotDone> {
    let failed = |_| NotDone::NotNow;
    let search = |filter: StudyFilter, limit| {
        let query = StudyQuery {
            filter,
            separate: true,
            limit,
            ..StudyQuery::default()
        };
        Ok::<_, NotDone>(library.studies(&query).map_err(failed)?.rows)
    };
    let of_patient = |id: &str| StudyFilter {
        patient_id: id.into(),
        ..StudyFilter::default()
    };
    let one_patient = |rows: &[StudyRow]| match rows {
        [] => Err(NotDone::NotFound),
        [first, others @ ..] if others.iter().any(|r| r.patient != first.patient) => {
            Err(NotDone::SeveralPatients)
        }
        _ => Ok(()),
    };
    match order {
        Order::Study {
            patient_id,
            study_id,
            study_uid,
            accession_number,
        } => {
            let mut rows = match study_uid.is_empty() {
                false => library
                    .studies_by_study_instance_uid(study_uid)
                    .map_err(failed)?,
                true => {
                    let mut filter = of_patient(patient_id);
                    filter.accession_number.clone_from(accession_number);
                    search(filter, None)?
                }
            };
            let fits = |wanted: &str, has: &str| wanted.is_empty() || wanted == has.trim();
            rows.retain(|r| {
                fits(patient_id, &r.patient_id)
                    && fits(study_id, &r.study_id)
                    && fits(accession_number, &r.accession_number)
            });
            one_patient(&rows)?;
            // The latest one, when a number was used more than once for the patient.
            let latest = rows
                .iter()
                .max_by(|a, b| (&a.study_date, &a.study_time).cmp(&(&b.study_date, &b.study_time)));
            let study = latest.ok_or(NotDone::NotFound)?.clone();
            Ok(Match {
                show: Show::Study(library.shown_in(study.id), None),
                studies: vec![study],
            })
        }
        Order::Series {
            patient_id,
            series_uid,
        } => {
            let mut rows = search(of_patient(patient_id), None)?;
            rows.retain(|r| r.patient_id.trim() == patient_id);
            rows.truncate(MOST);
            let mut found = Vec::new();
            for row in rows {
                let series = library.series(row.id).map_err(failed)?;
                let fits = |s: &&viewer_library::SeriesRow| {
                    s.series_instance_uids.iter().any(|uid| uid == series_uid)
                };
                if let Some(series) = series.iter().find(fits) {
                    found.push((row, series.id));
                }
            }
            let (rows, ids): (Vec<_>, Vec<_>) = found.into_iter().unzip();
            one_patient(&rows)?;
            Ok(Match {
                show: Show::Study(library.shown_in(rows[0].id), Some(ids[0])),
                studies: rows.into_iter().take(1).collect(),
            })
        }
        Order::Patient { name, id } => {
            let mut filter = of_patient(id);
            filter.patient_name = name.replace('^', " ");
            let mut rows = search(filter, None)?;
            rows.retain(|r| {
                (id.is_empty() || r.patient_id.trim() == id)
                    && (name.is_empty() || same_name(&r.patient_name, name))
            });
            one_patient(&rows)?;
            Ok(Match {
                show: Show::List(rows.iter().map(|r| library.shown_in(r.id)).collect()),
                studies: rows,
            })
        }
    }
}

enum Answer {
    /// Of a link.
    Link(Result<Match, NotDone>),
    /// Of a program, which waits.
    Call(Match, Sender<Result<Done, NotDone>>),
    Links(Vec<(&'static str, Owner)>),
}

/// Set for a program that a script drives, such as `--flow`.
static UNATTENDED: AtomicBool = AtomicBool::new(false);

/// What a script switches on must not change this computer.
pub fn unattended() {
    UNATTENDED.store(true, Ordering::Relaxed);
}

/// Has Windows give the chosen links to this program, and no others.
fn register(settings: &Settings, library: &Library) -> Vec<(&'static str, Owner)> {
    let wanted = [
        settings.links,
        settings.links_of_horos,
        settings.links_of_horos,
    ];
    if cfg!(test) || UNATTENDED.load(Ordering::Relaxed) {
        let owner = |on| if on { Owner::Ours } else { Owner::Nobody };
        return SCHEMES.into_iter().zip(wanted.map(owner)).collect();
    }
    // Always with its library: without one the program begins with the one that was open last.
    let program = std::env::current_exe().ok();
    let command = program.and_then(|p| links::command(&p, Some(library.root())));
    let set = |(scheme, on): (&'static str, bool)| {
        let command = command.as_deref().filter(|_| on);
        (scheme, links::set(scheme, command))
    };
    SCHEMES.into_iter().zip(wanted).map(set).collect()
}

struct Desk {
    post: Post<Answer>,
    mail: Receiver<Answer>,
}

#[derive(Default)]
pub struct Control {
    desk: Option<Desk>,
    server: Option<Server>,
    pub page: Page,
    /// Something is looked up for a link. More links have to wait for the user.
    looks: bool,
    /// The user has to answer this.
    pub question: Option<Result<Match, NotDone>>,
}

/// Lets programs in. What they ask for is looked up on a thread of the server.
fn serve(desk: &Desk, port: u16, token: &str, cx: &FeatureContext) -> std::io::Result<Server> {
    let (library, post) = (cx.services.library.clone(), desk.post.clone());
    Server::start(port, token, move |asked: Asked| {
        match find(&library, &asked.order) {
            Ok(found) => post.send(Answer::Call(found, asked.answer)),
            Err(why) => return asked.answer.send(Err(why)).is_ok(),
        }
        true
    })
}

impl Control {
    /// Begins or ends what the settings say.
    fn follow(&mut self, cx: &FeatureContext) {
        // The port is free again before it is taken.
        self.server = None;
        self.page.runs = None;
        let Some(desk) = &self.desk else {
            return;
        };
        let settings = &cx.settings.control;
        if settings.calls {
            self.page.runs = Some(match settings.token.open().filter(|t| !t.is_empty()) {
                None => Err("the token cannot be read. Make a new one".into()),
                Some(token) => match serve(desk, settings.port, &token, cx) {
                    Ok(server) => {
                        let address = server.address();
                        self.server = Some(server);
                        Ok(address)
                    }
                    Err(e) => Err(match e.kind() {
                        std::io::ErrorKind::AddrInUse => "another program uses this port".into(),
                        kind => kind.to_string(),
                    }),
                },
            });
        }
    }

    fn register(&self, cx: &FeatureContext) {
        let Some(post) = self.desk.as_ref().map(|d| d.post.clone()) else {
            return;
        };
        let (settings, library) = (cx.settings.control.clone(), cx.services.library.clone());
        let work = move |_: &crate::tasks::Bus| {
            post.send(Answer::Links(register(&settings, &library)));
        };
        if let Err(e) = cx.services.tasks.detached("links", work) {
            cx.services.ask(Request::Trouble(e));
        }
    }

    /// Takes over the settings of the page.
    pub fn save(&mut self, cx: &mut FeatureContext) {
        let Some(settings) = self.page.read(&cx.settings.control) else {
            return;
        };
        cx.settings.control = settings;
        cx.services.ask(Request::SaveSettings);
        self.page.form = None;
        self.follow(cx);
        self.register(cx);
    }

    fn link(&mut self, order: Order, cx: &FeatureContext) {
        let settings = &cx.settings.control;
        if !settings.links && !settings.links_of_horos {
            let text = "A link asked for a study. Links are switched off, so nothing was opened.";
            return cx.services.ask(Request::Trouble(text.into()));
        }
        // A page can send any number of them. The user answers one.
        if self.looks || self.question.is_some() {
            return;
        }
        let Some(post) = self.desk.as_ref().map(|d| d.post.clone()) else {
            return;
        };
        let library = cx.services.library.clone();
        let work = move |_: &crate::tasks::Bus| post.send(Answer::Link(find(&library, &order)));
        match cx.services.tasks.detached("link", work) {
            Ok(()) => self.looks = true,
            Err(e) => cx.services.ask(Request::Trouble(e)),
        }
    }

    /// Asks about a link, in a strip of the window.
    pub fn ask_ui(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        if let Some(question) = &self.question
            && let Some(show) = ask(ui, question, cx.settings.viewer.hide_identity)
        {
            self.answer(show, cx);
        }
    }

    /// The answer of the user to a link.
    pub fn answer(&mut self, show: bool, cx: &FeatureContext) {
        if let Some(Ok(found)) = self.question.take()
            && show
        {
            found.show(cx);
        }
    }
}

impl Feature for Control {
    fn name(&self) -> &'static str {
        "Links and Other Programs"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        let (post, mail) = cx.services.tasks.bus.mailbox();
        self.desk = Some(Desk { post, mail });
        self.follow(cx);
        let settings = &cx.settings.control;
        if settings.links || settings.links_of_horos {
            // The program may be in another place than before.
            self.register(cx);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        match command {
            Command::Link(order) => self.link(order, cx),
            _ => cx
                .services
                .ask(Request::Show(FeatureTab(Kind::Control, TAB))),
        }
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        let answers: Vec<Answer> = match &self.desk {
            Some(desk) => desk.mail.try_iter().collect(),
            None => return,
        };
        for answer in answers {
            match answer {
                Answer::Link(found) => (self.looks, self.question) = (false, Some(found)),
                Answer::Call(found, program) => {
                    // Whoever has given up does not get it later.
                    if program.send(Ok(found.answer())).is_ok() {
                        found.show(cx);
                        cx.services.ask(Request::Notice(found.notice().into()));
                    }
                }
                Answer::Links(owners) => self.page.owners = owners,
            }
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if self.page.ui(ui, cx) {
            self.save(cx);
        }
    }

    fn serves(&self) -> Option<String> {
        let server = self.server.as_ref()?;
        let port = server.address().port();
        Some(format!("Calls of other programs on port {port}"))
    }

    fn settled(&self) -> bool {
        !self.looks
    }

    fn begin_close(&mut self) {
        self.server = None;
    }
}
