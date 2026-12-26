//! "Compress DICOM files" and "Decompress DICOM files": without loss, on a thread of its own,
//! while the studies are closed. The library compares every new file with the old one before it
//! takes its place.

use super::dialog::{Asked, Dialog, choose, close};
use super::incoming::Incoming;
use super::work::Done;
use super::{Activity, Browser, BrowserContext, Request, words};
use crate::theme;
use eframe::egui::{self, Button, Ui};
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use viewer_library::{ImageId, LeftAlone, Library, RecodeReport, RecodeStopped, Recoder, StudyId};
use viewer_media::{Recode, Unsuitable};

/// Stays free on the drive, as with an import.
const MIN_FREE: u64 = 1 << 30;

struct Files(Recode);

impl Recoder<Unsuitable> for Files {
    fn space(&self, from: &Path) -> io::Result<Result<u64, Unsuitable>> {
        self.0.space(from)
    }

    fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), Unsuitable>> {
        self.0.write(from, to)
    }
}

/// How far it is. Shared with the thread that does the work.
#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    /// 0 until the files are counted.
    all: AtomicUsize,
    cancel: AtomicBool,
}

/// What goes on. One at a time.
pub struct Packing {
    how: Recode,
    studies: Vec<StudyId>,
    progress: Arc<Progress>,
    /// Its windows are closed first.
    begun: bool,
    asked_to_close: bool,
}

impl Packing {
    pub fn has_begun(&self) -> bool {
        self.begun
    }

    pub fn stop(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

pub struct PackDialog {
    how: Recode,
    studies: Vec<StudyId>,
    state: State,
    focused: bool,
}

enum State {
    Question,
    Running,
    /// What to tell, and whether something did not work.
    Ended(Vec<String>, bool),
}

fn name(how: Recode) -> &'static str {
    match how {
        Recode::Compress => "Compress DICOM files",
        Recode::Decompress => "Decompress DICOM files",
    }
}

impl PackDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser, cx: &BrowserContext) -> bool {
        ui.heading(name(self.how));
        match &self.state {
            State::Question => {
                ui.label(match self.how {
                    Recode::Compress => {
                        "The images are stored with JPEG 2000 without loss. They need less room \
                         and look the same: every pixel and every other value stays what it is."
                    }
                    Recode::Decompress => {
                        "The images are stored without compression, for programs that cannot read \
                         compressed ones. They need more room."
                    }
                });
                ui.label(
                    "Each new file is compared with the old one before it takes its place. What \
                     is compressed with loss already stays as it is, and so do locked studies \
                     and files outside of the library folder.",
                );
                ui.label(
                    "The old files go when nothing reads them any more. Until then more room is \
                     needed: close tabs with prints, films or Meta-Data first when the drive is \
                     nearly full.",
                );
                let open = cx.open_studies.iter().any(|s| self.studies.contains(s));
                if open {
                    ui.label("Studies that are open are closed first.");
                }
                ui.add_space(8.0);
                let yes = match self.how {
                    Recode::Compress => "Compress",
                    Recode::Decompress => "Decompress",
                };
                let yes = format!("{yes} {}", words::studies(self.studies.len()));
                let ready = list.packing.is_none() && cx.importing.is_none();
                if cx.importing.is_some() {
                    ui.colored_label(theme::WARN, "An import is running. Wait for its end first.");
                }
                match choose(ui, &yes, ready, false, &mut self.focused) {
                    Asked::Yes => {
                        list.pack(self.how, self.studies.clone());
                        self.state = State::Running;
                        false
                    }
                    Asked::Cancel => true,
                    Asked::Open => false,
                }
            }
            State::Running => {
                let Some(packing) = &list.packing else {
                    return true;
                };
                let activity = packing.activity();
                ui.label(&activity.detail);
                theme::progress(ui, ui.available_width(), activity.part);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let on = !packing.progress.cancel.load(Ordering::Relaxed);
                    if ui.add_enabled(on, Button::new("Stop")).clicked() {
                        packing.progress.cancel.store(true, Ordering::Relaxed);
                    }
                    ui.button("Go on in the background").clicked()
                })
                .inner
            }
            State::Ended(texts, trouble) => {
                for (i, text) in texts.iter().enumerate() {
                    let color = match *trouble && i > 0 {
                        true => theme::WARN,
                        false => theme::TEXT,
                    };
                    ui.colored_label(color, text);
                }
                ui.add_space(8.0);
                close(ui, &mut self.focused)
            }
        }
    }
}

impl Packing {
    pub fn activity(&self) -> Activity {
        let (done, all) = (
            self.progress.done.load(Ordering::Relaxed),
            self.progress.all.load(Ordering::Relaxed),
        );
        Activity {
            title: match self.how {
                Recode::Compress => "Compressing".into(),
                Recode::Decompress => "Decompressing".into(),
            },
            detail: match () {
                _ if self.progress.cancel.load(Ordering::Relaxed) => "Stopping".into(),
                _ if all == 0 => "Looking at the files".into(),
                _ => format!("{done} of {all} files"),
            },
            part: (all > 0).then(|| done as f32 / all as f32),
            tab: None,
        }
    }
}

impl Browser {
    /// What the open dialog says at its end. For the tests and `--flow`.
    pub fn packing_said(&self) -> Option<String> {
        match &self.dialog {
            Some(Dialog::Pack(PackDialog {
                state: State::Ended(texts, _),
                ..
            })) => Some(texts.join(" ")),
            _ => None,
        }
    }

    pub fn ask_pack(&mut self, how: Recode) {
        let studies = self.selected();
        if studies.is_empty() {
            return;
        }
        // The one that goes on is shown, to see it or to stop it.
        let (how, state) = match &self.packing {
            Some(packing) => (packing.how, State::Running),
            None => (how, State::Question),
        };
        self.dialog = Some(Dialog::Pack(PackDialog {
            how,
            studies,
            state,
            focused: false,
        }));
    }

    pub fn activities(&self) -> impl Iterator<Item = Activity> {
        let packing = self.packing.as_ref().map(Packing::activity);
        let incoming = self.incoming.as_ref().map(Incoming::activity);
        packing.into_iter().chain(incoming)
    }

    pub(super) fn pack(&mut self, how: Recode, studies: Vec<StudyId>) {
        if self.packing.is_none() {
            self.packing = Some(Packing {
                how,
                studies,
                progress: Arc::default(),
                begun: false,
                asked_to_close: false,
            });
        }
    }

    pub(super) fn packs(&self, study: StudyId) -> bool {
        let packing = self.packing.as_ref();
        packing.is_some_and(|p| p.studies.contains(&study))
    }

    pub(super) fn pack_without(&mut self, study: StudyId) {
        let waits = |p: &Packing| !p.begun && p.studies.contains(&study);
        if self.packing.as_ref().is_some_and(waits) {
            self.packing = None;
            self.say(
                "The files stay as they are, because a study stays open.",
                false,
            );
        }
    }

    pub(super) fn go_on_packing(&mut self, ctx: &egui::Context, cx: &mut BrowserContext) {
        let Some(packing) = &mut self.packing else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        if packing.begun || cx.merges_asked {
            return;
        }
        // Windows does not remove a file that is open, and a window would miss its images.
        let open = cx.open_studies.iter().copied();
        let open: Vec<StudyId> = open.filter(|s| packing.studies.contains(s)).collect();
        if !open.is_empty() {
            if !std::mem::replace(&mut packing.asked_to_close, true) {
                cx.requests.push(Request::CloseStudies(open));
            }
            ctx.request_repaint();
            return;
        }
        packing.begun = true;
        let (how, studies) = (packing.how, packing.studies.clone());
        let progress = Arc::clone(&packing.progress);
        self.long(move |library| {
            let report = work(library, how, &studies, &progress);
            Done::Packed(report.map_err(|e| e.to_string()))
        });
    }

    pub(super) fn packed(&mut self, report: Result<RecodeReport<Unsuitable>, String>) {
        let Some(packing) = self.packing.take() else {
            return;
        };
        let (texts, trouble) = match report {
            Ok(report) => summary(packing.how, &report),
            Err(e) => (vec![format!("It was stopped by an error: {e}")], true),
        };
        let studies = packing.studies.clone();
        self.outbox.push(Request::StudiesChanged(studies));
        self.forget_pictures = true;
        match &mut self.dialog {
            Some(Dialog::Pack(dialog)) if matches!(dialog.state, State::Running) => {
                dialog.state = State::Ended(texts, trouble);
                dialog.focused = false;
            }
            _ => {
                let text = format!("{}: {}", name(packing.how), texts.join(" "));
                self.say(text, trouble);
            }
        }
        self.refresh();
    }
}

/// Runs on its own thread.
fn work(
    library: &Library,
    how: Recode,
    studies: &[StudyId],
    progress: &Progress,
) -> viewer_library::Result<RecodeReport<Unsuitable>> {
    let mut images: Vec<ImageId> = Vec::new();
    for study in studies {
        images.extend(library.study_files(*study)?.iter().map(|f| f.image));
    }
    progress.all.store(images.len(), Ordering::Relaxed);
    library.recode(&images, MIN_FREE, &Files(how), &progress.cancel, &|done| {
        // They end out of turn.
        progress.done.fetch_max(done, Ordering::Relaxed);
    })
}

fn why(left: LeftAlone<Unsuitable>) -> (String, bool) {
    match left {
        LeftAlone::Refused(why) => (why.to_string(), false),
        LeftAlone::Linked => ("outside of the library folder".into(), false),
        LeftAlone::Locked => ("in a locked study".into(), false),
        LeftAlone::Damaged => ("missing or damaged".into(), true),
        LeftAlone::NotTheSame => ("the new file was not exactly the same".into(), true),
        LeftAlone::Changed => ("changed or deleted meanwhile".into(), false),
        LeftAlone::Failed(e) => (format!("could not be read or written: {e}"), true),
    }
}

/// The first line is what was done, the others why something was not.
fn summary(how: Recode, report: &RecodeReport<Unsuitable>) -> (Vec<String>, bool) {
    let done = match how {
        Recode::Compress => "compressed",
        Recode::Decompress => "decompressed",
    };
    let files = words::count(report.done as u64, "file was", "files were");
    let mut texts = vec![match report.done {
        0 => format!("No file was {done}."),
        _ => format!(
            "{files} {done}: {} before, {} now.",
            words::size(report.before),
            words::size(report.after)
        ),
    }];
    match report.stopped {
        Some(RecodeStopped::Cancelled) => texts.push("It was stopped before the end.".into()),
        Some(RecodeStopped::DiskFull) => {
            texts.push("It was stopped, because there is not enough free space.".into());
        }
        None => {}
    }
    let mut reasons: BTreeMap<(String, bool), u64> = BTreeMap::new();
    for (_, left) in &report.left {
        *reasons.entry(why(*left)).or_default() += 1;
    }
    let mut trouble = report.stopped == Some(RecodeStopped::DiskFull);
    for ((why, bad), n) in reasons {
        trouble |= bad;
        let files = words::count(n, "file stays", "files stay");
        texts.push(format!("{files} as before: {why}."));
    }
    (texts, trouble)
}
