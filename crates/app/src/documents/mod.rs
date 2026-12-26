//! Structured reports of other programs as text to read, with ways to the images that they name,
//! and PDFs page by page.
//! Horos makes a web page of them with another program and shows that.
//!
//! The files are only read. What is a report of ours about ROIs is drawn on the images instead.

mod page;
#[cfg(test)]
mod tests;
mod work;

use crate::feature::{Command, Feature, FeatureContext, FeatureTab, Kind, Request};
use crate::report::pages::Drawn;
use crate::shell::Opener;
use crate::tasks::Post;
use crate::theme;
use eframe::egui::Ui;
pub use page::DocumentPage;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use viewer_library::{SeriesId, SeriesRow, StudyId};

/// In menus.
pub const NAME: &str = "Structured Reports and PDFs\u{2026}";

/// Results of work on other threads, with the number of the tab.
pub struct Answer(u32, Step);

pub enum Step {
    Papers(Result<work::Papers, String>),
    Read(usize, Result<Arc<work::Read>, String>),
    /// A page of this PDF.
    Drawn(Arc<Vec<u8>>, Result<Drawn, String>),
    /// What there is to be said after a copy was made.
    Copied(Result<Option<String>, String>),
}

/// Asks for the file of a copy. `None` when the user has cancelled.
pub type Pick = fn() -> Pin<Box<dyn Future<Output = Option<PathBuf>> + Send>>;

/// How a PDF leaves the program.
#[derive(Clone, Copy)]
pub struct How {
    pub pick: Pick,
    pub open: Opener,
}

impl Default for How {
    fn default() -> Self {
        Self {
            pick: || {
                let dialog = rfd::AsyncFileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .set_file_name("Document.pdf")
                    .save_file();
                Box::pin(async { dialog.await.map(|f| f.path().to_owned()) })
            },
            open: crate::shell::open_file,
        }
    }
}

#[derive(Default)]
pub struct Documents {
    pub how: How,
    pub pages: BTreeMap<u32, DocumentPage>,
    last: u32,
    mail: Option<(Post<Answer>, Receiver<Answer>)>,
}

/// Shows the documents of a study, beginning with those of a series.
pub fn ask(study: StudyId, series: Option<SeriesId>) -> Request {
    Request::To(Kind::Documents, Command::Documents(study, series))
}

/// Whether a series may have a document to read instead of images. Those with our own ROIs have
/// none.
pub fn may_have(series: &SeriesRow) -> bool {
    // PDFs come with all kinds of modalities. These have neither text nor pages.
    const NEVER: [&str; 11] = [
        "PR", "REG", "RTDOSE", "RTPLAN", "RTRECORD", "RTSTRUCT", "SEG", "FID", "RWV", "M3D", "HC",
    ];
    let kind = !NEVER.contains(&series.modality.as_str());
    series.frame_count == 0 && kind && !crate::roi::is_roi_series(series)
}

impl Documents {
    fn open(&mut self, tab: u32, study: StudyId, series: Option<SeriesId>) {
        if let Some((post, _)) = &self.mail {
            self.last = self.last.max(tab);
            let page = DocumentPage::new(tab, study, series, post.clone());
            self.pages.insert(tab, page);
        }
    }
}

impl Feature for Documents {
    fn name(&self) -> &'static str {
        "Document"
    }

    fn start(&mut self, cx: &mut FeatureContext) {
        self.mail = Some(cx.services.tasks.bus.mailbox());
    }

    fn logic(&mut self, cx: &mut FeatureContext) {
        while let Some(Answer(tab, step)) = self.mail.as_ref().and_then(|m| m.1.try_recv().ok()) {
            if let Some(page) = self.pages.get_mut(&tab) {
                page.receive(step, cx.services.tasks.bus.ctx());
            }
        }
        for page in self.pages.values_mut() {
            page.logic(cx);
        }
    }

    fn command(&mut self, command: Command, cx: &mut FeatureContext) {
        let Command::Documents(study, series) = command else {
            return;
        };
        // One for each study.
        let old = self.pages.iter_mut().find(|p| p.1.study == study);
        let tab = match old {
            Some((tab, page)) => {
                page.show(series);
                *tab
            }
            None => {
                self.open(self.last + 1, study, series);
                self.last
            }
        };
        cx.services
            .ask(Request::Show(FeatureTab(Kind::Documents, tab)));
    }

    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext) {
        match self.pages.get_mut(&tab) {
            Some(page) => page.ui(ui, self.how, cx),
            None => theme::notice(ui, ui.max_rect(), "Nothing to show", "", theme::DIM),
        }
    }

    fn tab_closed(&mut self, tab: u32) {
        self.pages.remove(&tab);
    }

    fn settled(&self) -> bool {
        self.pages.values().all(DocumentPage::settled)
    }

    fn state(&self) -> String {
        let states = self.pages.values().map(DocumentPage::state);
        states.collect::<Vec<_>>().join("; ")
    }

    fn begin_close(&mut self) {
        self.pages.values().for_each(DocumentPage::stop);
    }

    fn save(&self) -> Value {
        let page = |(tab, p): (&u32, &DocumentPage)| {
            json!({
                "tab": tab,
                "study": p.study.0,
                "series": p.series.map(|s| s.0),
            })
        };
        Value::Array(self.pages.iter().map(page).collect())
    }

    fn restore(&mut self, saved: &Value, _: &mut FeatureContext) {
        for value in saved.as_array().into_iter().flatten() {
            let tab = value["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            if let (Some(tab), Some(study)) = (tab, value["study"].as_i64()) {
                self.open(tab, StudyId(study), value["series"].as_i64().map(SeriesId));
            }
        }
    }
}
