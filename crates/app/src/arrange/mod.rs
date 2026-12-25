//! What the user arranges: how studies open, what comes back together, and the keys.

mod keys_page;
mod page;
mod protocols;
#[cfg(test)]
mod tests;
pub mod workspaces;
mod workspaces_page;

use crate::feature::{Feature, FeatureContext, Request};
use crate::keys;
use crate::pacs::widgets::{page, page_look};
use crate::tasks::Post;
use eframe::egui::{ScrollArea, Ui};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use viewer_library::StudyRow;
use workspaces::{Draft, Kept, Opened};

/// The tabs.
pub const PROTOCOLS: u32 = 1;
pub const WORKSPACES: u32 = 2;
pub const KEYS: u32 = 3;

/// A change is written when nothing else was changed for so long.
const PAUSE: Duration = Duration::from_millis(800);

/// The file, and the patient of each workspace in it.
pub type Read = Result<(Kept, Vec<Option<StudyRow>>), String>;

pub enum Answer {
    Kept(Read),
    /// Saved, with how many studies and windows of others were left out.
    Saved(Result<usize, String>),
    /// The one with this name.
    Opened(String, Result<Box<Opened>, String>),
}

/// What the flow does without the mouse.
pub enum Wish {
    /// What is open, under this name.
    Save(String),
    Open(String),
}

#[derive(Default)]
pub struct Arrange {
    wish: Option<Wish>,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    protocols: protocols::Editor,
    workspaces: workspaces_page::Page,
    keys: keys_page::Page,
    /// Settings that are not written yet.
    changed: Option<Instant>,
}

impl Arrange {
    /// What is open can be saved under a name now.
    pub fn begin_workspace(&mut self, draft: Draft, about: String) {
        self.workspaces.begin(draft, about);
    }

    pub fn wish(&mut self, wish: Wish) {
        self.wish = Some(wish);
    }

    pub fn has(&self, workspace: &str) -> bool {
        self.workspaces.names().contains(&workspace)
    }

    /// Before the end of the program.
    pub fn is_unsaved(&self) -> bool {
        self.changed.is_some()
    }

    #[cfg(test)]
    pub fn workspaces_mut(&mut self) -> &mut workspaces_page::Page {
        &mut self.workspaces
    }
}

impl Feature for Arrange {
    fn name(&self) -> &'static str {
        "Arrangement"
    }

    fn title(&self, tab: u32) -> String {
        match tab {
            PROTOCOLS => "Hanging Protocols",
            WORKSPACES => "Workspaces",
            _ => "Keyboard Shortcuts",
        }
        .into()
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        let Some((post, answers)) = &self.mail else {
            return;
        };
        while let Ok(answer) = answers.try_recv() {
            self.workspaces.receive(answer, cx, post);
        }
        // After the page has read the file.
        if self.workspaces.is_read() {
            match self.wish.take() {
                Some(Wish::Save(name)) => self.workspaces.save_as(name, cx, post),
                Some(Wish::Open(name)) => self.workspaces.open(&name, cx, post),
                None => {}
            }
        }
        self.keys.logic();
        if let Some(since) = self.changed {
            if since.elapsed() >= PAUSE {
                self.changed = None;
                cx.services.ask(Request::SaveSettings);
            } else {
                cx.services.tasks.bus.ctx().request_repaint_after(PAUSE);
            }
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            ScrollArea::vertical()
                .id_salt(("arrange", tab))
                .auto_shrink([false, false])
                .show(ui, |ui| match tab {
                    PROTOCOLS => {
                        if self.protocols.ui(ui, &mut cx.settings.viewer.protocols.0) {
                            self.changed = Some(Instant::now());
                        }
                    }
                    WORKSPACES => {
                        if let Some((post, _)) = &self.mail {
                            self.workspaces.ui(ui, cx, post);
                        }
                    }
                    _ => {
                        if self.keys.ui(ui, &mut cx.settings.keys, cx.keys) {
                            keys::use_settings(&cx.settings.keys);
                            self.changed = Some(Instant::now());
                        }
                    }
                });
        });
    }

    fn tab_closed(&mut self, tab: u32) {
        match tab {
            WORKSPACES => self.workspaces.leave(),
            KEYS => self.keys = Default::default(),
            _ => {}
        }
        // At the next look.
        if self.changed.is_some() {
            self.changed = Instant::now().checked_sub(PAUSE);
        }
    }

    fn settled(&self) -> bool {
        self.workspaces.settled() && self.changed.is_none() && self.wish.is_none()
    }
}
