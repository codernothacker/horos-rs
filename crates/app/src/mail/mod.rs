//! "Send by E-mail": images or whole studies in a new message of the user's own mail program.
//!
//! This program never sends anything itself, and it knows no mail server and no password. It
//! writes the files, without patient data unless somebody decides otherwise each time, and has
//! the mail program open a draft with them.

pub mod mapi;
mod page;
#[cfg(test)]
mod tests;
mod work;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::Post;
use crate::{movie, theme};
use eframe::egui::Ui;
use page::Step;
pub use page::{MailPage, Pictures};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::StudyId;
pub use work::{new_folder, remove};

/// Results of work on other threads, with the number of the tab.
pub struct Answer(u32, Step);

pub struct Mail {
    pub pages: BTreeMap<u32, MailPage>,
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    /// Every thread that writes has a copy.
    writing: Arc<()>,
    opener: mapi::Opener,
}

impl Default for Mail {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            writing: Arc::default(),
            opener: mapi::open,
        }
    }
}

impl Feature for Mail {
    fn name(&self) -> &'static str {
        "Send by E-mail"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
        let _ = cx.services.tasks.detached("mail-clean", |_| work::clean());
    }

    fn logic(&mut self, _: &mut FeatureContext) {
        while let Some(Answer(tab, step)) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            match self.pages.get_mut(&tab) {
                Some(page) => page.receive(step),
                None => step.discard(),
            }
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let Some((post, _)) = &self.mail else {
            return;
        };
        // Also in a program that runs for weeks.
        let _ = cx.services.tasks.detached("mail-clean", |_| work::clean());
        self.last += 1;
        let mut page = MailPage::new(
            self.last,
            post.clone(),
            Arc::clone(&self.writing),
            self.opener,
        );
        match command {
            Command::Mail { studies, pictures } => page.of_studies(studies, pictures),
            Command::MailPictures(pictures) => page.of_pictures(pictures, cx),
            _ => return,
        }
        self.pages.insert(self.last, page);
        cx.services
            .ask(Request::Show(FeatureTab(Kind::Mail, self.last)));
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        match self.pages.get_mut(&tab) {
            Some(page) => page.ui(ui, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to send", "", theme::DIM),
        }
    }

    fn tab_closed(&mut self, tab: u32) {
        self.pages.remove(&tab);
    }

    fn settled(&self) -> bool {
        self.pages.values().all(MailPage::settled)
    }

    fn begin_close(&mut self) {
        self.pages.values().for_each(MailPage::cancel);
    }

    fn closing(&self) -> Option<&'static str> {
        (Arc::strong_count(&self.writing) > 1 + self.pages.len())
            .then_some("Stopping the files for the e-mail")
    }
}

/// Asks for a new message with these studies. Pictures of a single one can be chosen as well.
/// `pictures` asks for those that a viewer shows.
pub fn ask(studies: Vec<StudyId>, pictures: Option<Command>) -> Request {
    let pictures = pictures.or(match studies[..] {
        [study] => Some(Command::Images {
            study,
            series: None,
            shown: None,
            format: movie::Format::Jpeg,
        }),
        _ => None,
    });
    let pictures = pictures.map(Box::new);
    Request::To(Kind::Mail, Command::Mail { studies, pictures })
}
