//! Taking over a database of Horos. The work is in `viewer-migrate`; here are the choice of
//! the folder, what would happen, and what has happened. The folder of Horos is only read.

mod page;
#[cfg(test)]
mod tests;
mod words;
pub mod work;

use crate::browser::Activity;
use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::Post;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use viewer_migrate::{Progress, UseSign};
use work::{Busy, Dialog, Looked, Outcome, Purpose, Rules, Stopped};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {}

/// There is only one, so that two imports of the same database cannot run side by side.
const TAB: FeatureTab = FeatureTab(Kind::Migrate, 1);

/// Results of work on other threads.
pub enum Answer {
    Progress(Progress),
    Looked(Result<Box<Looked>, Stopped>),
    Taken(Result<Box<Outcome>, Stopped>),
    Rules(Rules),
    Saved(Result<PathBuf, String>),
    Picked(Purpose, Option<PathBuf>),
}

/// Which database, and how.
#[derive(Clone, Default)]
pub struct Order {
    pub folder: PathBuf,
    /// Of the images, when they are in another one.
    pub data: Option<PathBuf>,
    /// The user has said that Horos is not running.
    pub closed: bool,
}

pub struct Working {
    pub taking: bool,
    cancel: Arc<AtomicBool>,
    pub progress: Option<Progress>,
}

#[derive(Default)]
pub enum State {
    #[default]
    Choose,
    InUse(Vec<UseSign>),
    Working(Working),
    Ready(Arc<Looked>),
    Done(Arc<Outcome>),
}

pub struct Migrate {
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    pub state: State,
    pub order: Order,
    pub wrong: Option<String>,
    /// Smart albums of earlier imports.
    pub rules: Rules,
    /// The user is asked before a list of patients is written.
    pub asks_save: bool,
    pub saved: Option<Result<PathBuf, String>>,
    saving: bool,
    /// Every thread that works has a copy.
    busy: Arc<()>,
    picking: bool,
    /// What a dialog is wanted for.
    wants: Option<Purpose>,
    dialog: Dialog,
}

impl Default for Migrate {
    fn default() -> Self {
        Self {
            mail: None,
            state: State::Choose,
            order: Order::default(),
            wrong: None,
            rules: Rules::new(),
            asks_save: false,
            saved: None,
            saving: false,
            busy: Arc::default(),
            picking: false,
            wants: None,
            dialog: work::dialog,
        }
    }
}

impl Migrate {
    fn post(&self) -> Option<Post<Answer>> {
        self.mail.as_ref().map(|m| m.0.clone())
    }

    pub fn is_working(&self) -> bool {
        matches!(self.state, State::Working(_))
    }

    // Commands, used by the widgets, the tests and `--flow`.

    pub fn picked(&mut self, purpose: Purpose, path: PathBuf, cx: &FeatureContext) {
        match purpose {
            Purpose::Horos => {
                let folder = path;
                self.order = Order {
                    folder,
                    ..Order::default()
                };
                self.look(cx);
            }
            Purpose::Images => {
                self.order.data = Some(path);
                self.look(cx);
            }
            Purpose::Report => self.save(path, cx),
        }
    }

    /// The user says that Horos does not run.
    pub fn is_closed(&mut self, cx: &FeatureContext) {
        self.order.closed = true;
        self.look(cx);
    }

    /// Starts work, unless some is running.
    fn work(
        &mut self,
        taking: bool,
        cx: &FeatureContext,
        run: impl FnOnce(&AtomicBool, Post<Answer>) -> Answer + Send + 'static,
    ) {
        let Some(post) = self.post().filter(|_| !self.is_working()) else {
            return;
        };
        self.wrong = None;
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, busy) = (Arc::clone(&cancel), Busy(Arc::clone(&self.busy)));
        let started = cx.services.tasks.detached("horos-import", move |_| {
            let _busy = busy;
            let again = post.clone();
            let run = std::panic::AssertUnwindSafe(|| run(&stop, again));
            let answer = std::panic::catch_unwind(run).unwrap_or_else(|_| {
                let why = "An error in the program stopped this work. What was taken over is \
                           kept; the same folder can be taken over again.";
                let why = Stopped::Failed(why.into());
                match taking {
                    true => Answer::Taken(Err(why)),
                    false => Answer::Looked(Err(why)),
                }
            });
            post.send(answer);
        });
        match started {
            Ok(()) => {
                self.state = State::Working(Working {
                    taking,
                    cancel,
                    progress: None,
                });
            }
            Err(e) => self.wrong = Some(e),
        }
    }

    fn look(&mut self, cx: &FeatureContext) {
        self.saved = None;
        let (library, order) = (cx.services.library.clone(), self.order.clone());
        self.work(false, cx, move |cancel, post| {
            Answer::Looked(work::look(&library, &order, cancel, post).map(Box::new))
        });
    }

    pub fn start(&mut self, cx: &FeatureContext) {
        let State::Ready(looked) = &self.state else {
            return;
        };
        let (library, looked) = (cx.services.library.clone(), Arc::clone(looked));
        self.work(true, cx, move |cancel, post| {
            Answer::Taken(work::take(&library, &looked.source, cancel, post).map(Box::new))
        });
    }

    pub fn cancel(&self) {
        if let State::Working(working) = &self.state {
            working.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn again(&mut self) {
        if !self.is_working() {
            self.state = State::Choose;
            self.wrong = None;
            self.saved = None;
            self.asks_save = false;
        }
    }

    fn save(&mut self, path: PathBuf, cx: &FeatureContext) {
        let (State::Done(outcome), Some(post)) = (&self.state, self.post()) else {
            return;
        };
        let (outcome, data) = (Arc::clone(outcome), self.order.data.clone());
        let started = cx.services.tasks.detached("horos-report", move |_| {
            let saved = work::save(&outcome, data.as_deref(), &path);
            post.send(Answer::Saved(saved.map(|()| path)));
        });
        match started {
            Ok(()) => self.saving = true,
            Err(e) => self.saved = Some(Err(e)),
        }
    }

    fn read_rules(&self, cx: &FeatureContext) {
        if let Some(post) = self.post() {
            let library = cx.services.library.clone();
            let read = move |_: &crate::tasks::Bus| post.send(Answer::Rules(work::rules(&library)));
            // Without them the page only shows less.
            let _ = cx.services.tasks.detached("horos-rules", read);
        }
    }

    // Results

    fn receive(&mut self, answer: Answer, cx: &mut FeatureContext) {
        match answer {
            Answer::Progress(progress) => {
                if let State::Working(working) = &mut self.state {
                    working.progress = Some(progress);
                }
            }
            Answer::Looked(Ok(looked)) => self.state = State::Ready(Arc::from(looked)),
            Answer::Looked(Err(Stopped::InUse(signs))) => self.state = State::InUse(signs),
            Answer::Taken(Ok(outcome)) => {
                self.state = State::Done(Arc::from(outcome));
                self.changed(cx);
            }
            Answer::Looked(Err(why)) => {
                self.state = State::Choose;
                self.wrong = words::stopped(why);
            }
            Answer::Taken(Err(why)) => {
                self.state = State::Choose;
                self.wrong = words::stopped(why);
                // Something may have been done before.
                self.changed(cx);
            }
            Answer::Rules(rules) => self.rules = rules,
            Answer::Saved(saved) => {
                self.saving = false;
                self.saved = Some(saved);
            }
            Answer::Picked(purpose, path) => {
                self.picking = false;
                if let Some(path) = path {
                    self.picked(purpose, path, cx);
                }
            }
        }
    }

    /// The end must be seen, also when the tab was closed or is behind others.
    fn changed(&self, cx: &FeatureContext) {
        cx.services.ask(Request::LibraryChanged);
        cx.services.ask(Request::StudiesArrived);
        cx.services.ask(Request::Show(TAB));
        self.read_rules(cx);
    }

    fn folder(&self) -> &Path {
        &self.order.folder
    }
}

impl Feature for Migrate {
    fn name(&self) -> &'static str {
        "Horos database"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(answer) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            self.receive(answer, cx);
        }
        if let Some(purpose) = self.wants.take()
            && let Some(post) = self.post()
            && !std::mem::replace(&mut self.picking, true)
            && let Err(e) = (self.dialog)(cx.services.tasks, purpose, post)
        {
            self.picking = false;
            self.wrong = Some(e);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        if let Command::Open = command {
            self.read_rules(cx);
            cx.services.ask(Request::Show(TAB));
        }
    }

    fn ui(&mut self, _: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        self.page(ui, cx);
    }

    /// An import goes on, and shows its report at the end.
    fn tab_closed(&mut self, _: u32) {
        match &self.state {
            State::Working(w) if w.taking => {}
            State::Working(_) => self.cancel(),
            _ => self.again(),
        }
    }

    fn activity(&self) -> Vec<Activity> {
        let State::Working(w) = &self.state else {
            return Vec::new();
        };
        if !w.taking {
            return Vec::new();
        }
        let part = w.part().map(|p| p as f32);
        vec![Activity {
            title: "Taking over from Horos".into(),
            detail: part.map_or_else(String::new, |p| format!("{:.0} %", p * 100.0)),
            part,
            tab: Some(TAB),
        }]
    }

    fn status(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        if let State::Working(w) = &self.state
            && w.taking
        {
            let text = match w.part() {
                Some(part) => format!("Taking over from Horos, {:.0} %", part * 100.0),
                None => "Taking over from Horos".into(),
            };
            if ui.button(text).clicked() {
                cx.services.ask(Request::Show(TAB));
            }
        }
    }

    fn settled(&self) -> bool {
        !self.is_working() && !self.saving && !self.picking && self.wants.is_none()
    }

    fn begin_close(&mut self) {
        self.cancel();
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.busy) > 1).then_some("Stopping the import from Horos")
    }
}

impl Working {
    /// Of the longest phase.
    fn part(&self) -> Option<f32> {
        let progress = self.progress.filter(|p| p.total > 0)?;
        Some(progress.done as f32 / progress.total as f32)
    }
}
