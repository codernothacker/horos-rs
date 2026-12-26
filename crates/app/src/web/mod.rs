//! "Web Server": the studies of the library in a browser, and for other programs over DICOMweb.
//!
//! The work is in `viewer-web`. Here are its settings, its accounts and its access log. It is
//! off until somebody switches it on, open to other computers only after a second question, and
//! as long as it is open every window says so.

#[cfg(test)]
mod change_tests;
mod page;
mod share;
#[cfg(test)]
mod tests;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::{Post, Tasks};
use crate::theme;
use eframe::egui::Ui;
pub use page::{AccountForm, Form, Page, addresses, secret};
pub use share::Share;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use viewer_library::{Album, Library, StudyId};
use viewer_web::{Access, Account, Announced, WebEvent, WebServer, WebSettings, WebState, WebTls};

/// The only tab.
pub const TAB: u32 = 1;
/// Lines of the access log.
const LOG: u32 = 500;
/// Many requests are one change of the list.
const GATHER: Duration = Duration::from_millis(500);

/// What a user chooses with a dialog of the system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Purpose {
    Certificate,
    Key,
}

/// All that the page shows.
pub struct News {
    pub settings: WebSettings,
    pub state: WebState,
    pub announced: Announced,
    pub accounts: Vec<Account>,
    pub access: Vec<Access>,
    pub sessions: usize,
    pub albums: Vec<Album>,
    /// What to call the studies that are shared with an account. Those that are gone have none.
    pub studies: HashMap<StudyId, String>,
}

pub enum Answer {
    News(Box<News>),
    /// It cannot even be opened.
    Failed(String),
    Ended,
    /// The settings were stored, or why not.
    Saved(Result<(), String>),
    Account(Result<(), String>),
    Shared(Result<(), String>),
    /// A study is not shared with an account any more, or why it still is.
    TakenBack(Result<(), String>),
    /// Accounts have brought files for these studies.
    Stored(Vec<StudyId>),
    Certificate(Result<WebTls, String>),
    Picked(Purpose, Option<PathBuf>),
}

type Job = Box<dyn FnOnce(&WebServer, &Post<Answer>) + Send>;

enum Work {
    Do(Job),
    /// Something has happened, and files of accounts have come for these studies.
    Read(BTreeSet<StudyId>),
    Stop,
}

/// The way to the server, which has a thread of its own.
pub struct Link {
    work: Sender<Work>,
    ended: Arc<AtomicBool>,
    post: Post<Answer>,
}

struct Ending(Arc<AtomicBool>, Post<Answer>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
        self.1.send(Answer::Ended);
    }
}

fn news(server: &WebServer, library: &Library) -> Answer {
    let accounts = server.accounts().unwrap_or_default();
    let shared = accounts.iter().flat_map(|a| &a.shared).map(|s| s.study);
    let named = shared.filter_map(|id| Some((id, share::name(library, id)?)));
    Answer::News(Box::new(News {
        settings: server.settings(),
        state: server.state(),
        announced: server.announced(),
        studies: named.collect(),
        accounts,
        access: server.access(LOG).unwrap_or_default(),
        sessions: server.sessions(),
        albums: library.albums().unwrap_or_default(),
    }))
}

impl Link {
    fn start(library: Library, post: Post<Answer>) -> Result<Self, String> {
        let (work, list) = channel();
        let ended = Arc::new(AtomicBool::new(false));
        let (ending, answers) = (Ending(Arc::clone(&ended), post.clone()), post.clone());
        let again = work.clone();
        let run = move || {
            let _ending = ending;
            let server = match WebServer::open(library.clone()) {
                Ok(server) => server,
                Err(e) => return answers.send(Answer::Failed(e.to_string())),
            };
            follow(&server, again);
            answers.send(news(&server, &library));
            for work in list {
                match work {
                    Work::Do(job) => job(&server, &answers),
                    Work::Read(stored) if !stored.is_empty() => {
                        answers.send(Answer::Stored(stored.into_iter().collect()));
                    }
                    Work::Read(_) => {}
                    Work::Stop => break,
                }
                answers.send(news(&server, &library));
            }
            server.shutdown();
        };
        let thread = std::thread::Builder::new().name("web-server".into());
        let started = thread.spawn(run);
        started.map_err(|e| format!("could not start a thread: {}", e.kind()))?;
        Ok(Self { work, ended, post })
    }

    /// Calls `job` on the thread of the server, which then reads everything again.
    pub fn ask(&self, job: impl FnOnce(&WebServer, &Post<Answer>) + Send + 'static) {
        let _ = self.work.send(Work::Do(Box::new(job)));
    }
}

/// Has everything read again when something happens, but not for every request.
fn follow(server: &WebServer, work: Sender<Work>) {
    let events = server.events();
    let run = move || {
        while let Ok(event) = events.recv() {
            let mut stored = BTreeSet::new();
            let mut note = |event| {
                if let WebEvent::Stored(study) = event {
                    stored.insert(study);
                }
            };
            note(event);
            if event != WebEvent::State {
                std::thread::sleep(GATHER);
                events.try_iter().for_each(note);
            }
            if work.send(Work::Read(stored)).is_err() {
                return;
            }
        }
    };
    let thread = std::thread::Builder::new().name("web-events".into());
    let _ = thread.spawn(run);
}

/// The dialog of the system for a file. The answer comes as [`Answer::Picked`].
fn pick(tasks: &Tasks, purpose: Purpose, post: Post<Answer>) -> Result<(), String> {
    let dialog = rfd::AsyncFileDialog::new().set_title(match purpose {
        Purpose::Certificate => "Certificate of the web server (PEM)",
        Purpose::Key => "Key of the certificate (PEM)",
    });
    // Made on this thread, as macOS demands, and awaited on another one.
    let chosen = dialog.pick_file();
    tasks.detached("web-dialog", move |_| {
        let picked = pollster::block_on(chosen).map(|f| f.path().to_owned());
        post.send(Answer::Picked(purpose, picked));
    })
}

/// Everything after the first use.
pub struct Desk {
    pub link: Link,
    mail: Receiver<Answer>,
    pub page: Page,
}

#[derive(Default)]
pub struct Web {
    pub desk: Option<Desk>,
    failed: Option<String>,
}

impl Web {
    fn begin(&mut self, cx: &FeatureContext) {
        let (post, mail) = cx.services.tasks.bus.mailbox();
        match Link::start(cx.services.library.clone(), post) {
            Ok(link) => {
                self.failed = None;
                self.desk = Some(Desk {
                    link,
                    mail,
                    page: Page::default(),
                });
            }
            Err(e) => self.failed = Some(e),
        }
    }

    fn state(&self) -> Option<&WebState> {
        Some(&self.desk.as_ref()?.page.news.as_ref()?.state)
    }
}

impl Feature for Web {
    fn name(&self) -> &'static str {
        "Web Server"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        // Whoever has never used it does not get its threads and files.
        if WebServer::is_used(cx.services.library) {
            self.begin(cx);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::ShareStudies(studies) = command {
            if self.desk.is_none() && self.failed.is_none() {
                self.begin(cx);
            }
            if let Some(desk) = &mut self.desk {
                desk.page.share = Share::new(cx.services.library, &studies);
            }
        }
        cx.services.ask(Request::Show(FeatureTab(Kind::Web, TAB)));
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        let Some(desk) = &mut self.desk else {
            return;
        };
        while let Ok(answer) = desk.mail.try_recv() {
            match answer {
                Answer::Failed(why) => self.failed = Some(why),
                Answer::Ended => {
                    let why = "the web server has ended";
                    self.failed.get_or_insert_with(|| why.into());
                }
                Answer::Stored(studies) => {
                    cx.services.ask(Request::LibraryChanged);
                    for study in studies {
                        cx.services.ask(Request::ImagesArrived(study));
                    }
                }
                answer => desk.page.receive(answer),
            }
        }
        if let Some(purpose) = desk.page.wants.take()
            && let Err(e) = pick(cx.services.tasks, purpose, desk.link.post.clone())
        {
            cx.services.ask(Request::Trouble(e));
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        if self.desk.is_none() && self.failed.is_none() {
            self.begin(cx);
        }
        if let Some(why) = &self.failed {
            if cx.own_window {
                ui.painter().rect_filled(ui.max_rect(), 0.0, theme::PANEL);
            }
            let title = "The web server is not available";
            return theme::notice(ui, ui.max_rect(), title, why, theme::ERROR);
        }
        if let Some(desk) = &mut self.desk {
            desk.page.ui(ui, &desk.link, cx);
        }
    }

    fn warning(&self) -> Option<(String, String)> {
        match self.state()? {
            WebState::Running {
                address,
                others: true,
                ..
            } => Some((
                format!("Web server open to the network on port {}", address.port()),
                "Other computers of the network can reach the studies of this library with a \
                 browser. They need an account and a password for it."
                    .into(),
            )),
            _ => None,
        }
    }

    fn serves(&self) -> Option<String> {
        match self.state()? {
            WebState::Running { address, .. } => {
                Some(format!("The web server on port {}", address.port()))
            }
            _ => None,
        }
    }

    fn settled(&self) -> bool {
        self.failed.is_some() || self.desk.as_ref().is_none_or(|d| d.page.settled())
    }

    fn error(&self) -> Option<String> {
        self.failed.clone()
    }

    fn begin_close(&mut self) {
        if let Some(desk) = &self.desk {
            let _ = desk.link.work.send(Work::Stop);
        }
    }

    fn closing(&self) -> Option<&'static str> {
        let desk = self.desk.as_ref()?;
        let runs = !desk.link.ended.load(Ordering::Acquire);
        runs.then_some("Ending the web server")
    }
}
