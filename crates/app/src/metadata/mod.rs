//! "Meta-Data": all elements of a DICOM file as they are written in it.
//!
//! Horos lets the user change them. Here they are only shown: nothing in this folder opens a
//! file of the library for writing.

mod icons;
mod page;
#[cfg(test)]
mod tests;
mod work;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::tasks::{Post, Tasks};
use crate::theme;
use crate::toolbar::Look;
use crate::viewer::ViewId;
use eframe::egui::Ui;
pub use icons::Icon;
pub use page::MetaDataPage;
use page::Step;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;
use viewer_library::{ImageId, SeriesId, StudyId};
pub use work::outside_library;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub toolbar: Look,
}

/// Results of work on other threads, with the number of the tab.
pub struct Answer(u32, Step);

/// Asks for the name of a text file. The answer comes as [`Step::Picked`].
type Dialog = fn(&Tasks, u32, Post<Answer>) -> Result<(), String>;

pub struct MetaData {
    pub pages: BTreeMap<u32, MetaDataPage>,
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
    dialog: Dialog,
}

impl Default for MetaData {
    fn default() -> Self {
        Self {
            pages: BTreeMap::new(),
            last: 0,
            mail: None,
            dialog,
        }
    }
}

fn dialog(tasks: &Tasks, tab: u32, post: Post<Answer>) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let file = rfd::AsyncFileDialog::new()
        .set_title("Save the meta-data as text")
        .add_filter("Text", &["txt"])
        .set_file_name("Meta-Data.txt")
        .save_file();
    tasks.detached("meta-data-dialog", move |_| {
        let picked = pollster::block_on(file).map(|f| f.path().to_owned());
        post.send(Answer(tab, Step::Picked(picked)));
    })
}

/// A menu entry or button of the study list.
pub fn ask(study: StudyId, series: Option<SeriesId>) -> Request {
    let command = Command::MetaData {
        study,
        series,
        image: None,
        view: None,
    };
    Request::To(Kind::MetaData, command)
}

impl MetaData {
    /// Before each frame, with what the viewer has in its active tile. A window that belongs
    /// to a viewer shows the elements of that image.
    pub fn follow(&mut self, shown: impl Fn(ViewId) -> Option<(SeriesId, ImageId)>) {
        for page in self.pages.values_mut() {
            let now = page.view.filter(|_| page.follows).and_then(&shown);
            if let Some((series, image)) = now {
                page.go_to(series, image);
            }
        }
    }

    fn open(&mut self, tab: u32, page: impl FnOnce(Post<Answer>) -> MetaDataPage) {
        if let Some((post, _)) = &self.mail {
            self.last = self.last.max(tab);
            self.pages.insert(tab, page(post.clone()));
        }
    }
}

impl Feature for MetaData {
    fn name(&self) -> &'static str {
        "Meta-Data"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(Answer(tab, step)) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            if let Some(page) = self.pages.get_mut(&tab) {
                page.receive(step, cx);
            }
        }
        for (tab, page) in &mut self.pages {
            page.logic(cx);
            if std::mem::take(&mut page.wants_file)
                && let Some((post, _)) = &self.mail
            {
                match (self.dialog)(cx.services.tasks, *tab, post.clone()) {
                    Ok(()) => page.picking = true,
                    Err(e) => page.said = Some(Err(e)),
                }
            }
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let Command::MetaData {
            study,
            series,
            image,
            view,
        } = command
        else {
            return;
        };
        // A viewer has one, as in Horos.
        let old = view.and_then(|v| self.pages.iter_mut().find(|p| p.1.view == Some(v)));
        if let Some((tab, page)) = old {
            page.follows = true;
            let tab = FeatureTab(Kind::MetaData, *tab);
            return cx.services.ask(Request::Show(tab));
        }
        let tab = self.last + 1;
        self.open(tab, |post| {
            MetaDataPage::new(tab, study, series, image, view, post)
        });
        let tab = FeatureTab(Kind::MetaData, tab);
        cx.services.ask(Request::Show(tab));
        if view.is_some() {
            // Beside the images that it is about.
            cx.services.ask(Request::TearOff(tab));
        }
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        match self.pages.get_mut(&tab) {
            Some(page) => page.ui(ui, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to show", "", theme::DIM),
        }
    }

    fn tab_closed(&mut self, tab: u32) {
        // Work that still runs notices it, and its answers are not for anybody.
        self.pages.remove(&tab);
    }

    fn settled(&self) -> bool {
        self.pages.values().all(MetaDataPage::settled)
    }

    fn state(&self) -> String {
        let states = self.pages.values().map(MetaDataPage::state);
        states.collect::<Vec<_>>().join("; ")
    }

    fn begin_close(&mut self) {
        self.pages.values().for_each(MetaDataPage::stop);
    }

    fn save(&self) -> Value {
        let page = |(tab, p): (&u32, &MetaDataPage)| {
            json!({
                "tab": tab,
                "study": p.study.0,
                "series": p.series.map(|s| s.0),
                "image": p.image.map(|i| i.0),
            })
        };
        Value::Array(self.pages.iter().map(page).collect())
    }

    fn restore(&mut self, saved: &Value, _: &mut FeatureContext) {
        for value in saved.as_array().into_iter().flatten() {
            let tab = value["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            let (Some(tab), Some(study)) = (tab, value["study"].as_i64()) else {
                continue;
            };
            let series = value["series"].as_i64().map(SeriesId);
            let image = value["image"].as_i64().map(ImageId);
            self.open(tab, |post| {
                MetaDataPage::new(tab, StudyId(study), series, image, None, post)
            });
        }
    }
}
