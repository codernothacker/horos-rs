//! Pictures that a window for volumes has made, on their way to paper or into an e-mail. The
//! pages for that are those of the 2D viewer, so names, texts and warnings follow the same
//! rules. The library does not get these pictures.

use crate::feature::{Command, Kind, Request};
use crate::mpr::save as planes;
use crate::print::{Collected, Place};
use crate::roi::Drawing;
use crate::tasks::{Services, lock};
use crate::volume3d::save::{self as volumes, Named, Sources};
use eframe::egui::accesskit::Role;
use eframe::egui::{Button, Ui, WidgetInfo};
use std::fmt;
use std::path::PathBuf;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;
use viewer_engine::{
    CancelToken, DicomSource, FrameMaker, FrameSource, Joined, JoinedHow, LoadError, LoadedFrame,
    Viewport,
};
use viewer_film::Picture;
use viewer_library::{Library, SeriesId, StudyId};
use viewer_types::FrameRef;

/// From the menus of a window.
pub const ALL: [To; 3] = [To::Paper, To::Mail, To::Files];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Paper,
    Mail,
    /// JPEG, PNG or TIFF.
    Files,
}

/// What a picture is made of. It is a copy of the state of the window at that moment.
enum Work {
    /// With the measurements on each of them.
    Planes(Box<planes::Order>, Vec<Vec<Drawing>>),
    Volume(Box<volumes::Drawing>, SeriesId),
}

/// One picture. It is in main memory only.
struct One {
    frame: Arc<LoadedFrame>,
    study: StudyId,
    drawings: Arc<[Drawing]>,
}

impl fmt::Debug for One {
    /// Its header names the patient.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("One")
    }
}

impl FrameMaker for One {
    fn make(&self, _: &dyn FrameSource, _: &CancelToken) -> Result<LoadedFrame, LoadError> {
        Ok(LoadedFrame::clone(&self.frame))
    }
}

enum State {
    /// Nobody has made them, or somebody has given up.
    Waiting(Vec<Work>),
    /// A page is making them.
    Busy,
    Done(Vec<Arc<One>>),
}

/// The pictures of one order. They are made when a page asks for them for the first time.
pub struct Made {
    number: u64,
    /// The study that the window shows.
    pub study: StudyId,
    /// What they are, without a name.
    pub title: String,
    count: usize,
    /// One scale for the whole of each picture.
    pub has_scale: bool,
    /// At least one has something measured in it.
    pub is_measured: bool,
    notes: Vec<String>,
    state: Mutex<State>,
    changed: Condvar,
}

/// The work of a page that makes the pictures. What it does not finish is there for the next
/// one, whatever has happened.
struct Turn<'a> {
    made: &'a Made,
    work: Vec<Work>,
    done: Option<Vec<Arc<One>>>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *lock(&self.made.state) = match self.done.take() {
            Some(all) => State::Done(all),
            None => State::Waiting(std::mem::take(&mut self.work)),
        };
        self.made.changed.notify_all();
    }
}

/// How long a page waits for another one before it asks whether it is still wanted.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

impl fmt::Debug for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Made({}, {})", self.number, self.title)
    }
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

/// The measurements of a window are drawn, but nothing else that lies over its images.
const WITHOUT: &str = "Crosshairs, paths and other lines of the window are not in the pictures.";

impl Made {
    fn new(study: StudyId, title: String, count: usize, work: Vec<Work>, note: &str) -> Self {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let flat = |w: &Work| match w {
            Work::Planes(order, _) => matches!(order.content, planes::Content::Flat(..)),
            Work::Volume(..) => false,
        };
        let measured = |w: &Work| match w {
            Work::Planes(_, drawings) => drawings.iter().any(|d| !d.is_empty()),
            Work::Volume(drawing, _) => !drawing.drawings.is_empty(),
        };
        Self {
            number: NUMBER.fetch_add(1, Ordering::Relaxed),
            study,
            title,
            count,
            has_scale: work.iter().all(flat),
            is_measured: work.iter().any(measured),
            notes: vec![note.into()],
            state: Mutex::new(State::Waiting(work)),
            changed: Condvar::new(),
        }
    }

    /// Pictures of planes, each with what is measured in it.
    pub fn of_planes(title: String, orders: Vec<(planes::Order, Vec<Vec<Drawing>>)>) -> Self {
        let study = orders.first().map_or(StudyId(0), |o| o.0.study);
        let count = |o: &planes::Order| match &o.content {
            planes::Content::Flat(all, _) => all.len(),
            planes::Content::Phases(phases) => phases.plan.len(),
            planes::Content::Bent(_) => 1,
        };
        let count = orders.iter().map(|o| count(&o.0)).sum();
        let work = orders
            .into_iter()
            .map(|(o, d)| Work::Planes(Box::new(o), d));
        Self::new(study, title, count, work.collect(), WITHOUT)
    }

    pub fn of_volume(drawing: volumes::Drawing, study: StudyId, series: SeriesId) -> Self {
        let title = "3D picture".into();
        let measured = drawing.about.measured.is_some();
        let work = vec![Work::Volume(Box::new(drawing), series)];
        let note = match measured {
            true => {
                "The picture has as many pixels as it had on the screen. Lengths in it are not \
                 those in the patient, except for the values that are written beside them."
            }
            false => {
                "The picture has as many pixels as it had on the screen. Lengths in it are not \
                 those in the patient."
            }
        };
        Self::new(study, title, 1, work, note)
    }

    /// Rows and columns for one page.
    pub fn grid(&self) -> [u32; 2] {
        let count = u32::try_from(self.count.max(1)).unwrap_or(u32::MAX);
        let columns = (1..=4).find(|c| c * c >= count).unwrap_or(4);
        [count.div_ceil(columns).min(5), columns]
    }

    /// Makes them, or waits for the page that does. When that one is cancelled or fails, the
    /// next one makes them.
    fn all(&self, library: &Library, cancel: &CancelToken) -> Result<Vec<Arc<One>>, String> {
        let mut state = lock(&self.state);
        let work = loop {
            if cancel.is_cancelled() {
                return Err("Cancelled.".into());
            }
            match &mut *state {
                State::Done(all) => return Ok(all.clone()),
                State::Waiting(work) => {
                    let work = std::mem::take(work);
                    *state = State::Busy;
                    break work;
                }
                State::Busy => {
                    let waited = self.changed.wait_timeout(state, LOOK_AGAIN);
                    state = waited.unwrap_or_else(PoisonError::into_inner).0;
                }
            }
        };
        drop(state);
        let mut turn = Turn {
            made: self,
            work,
            done: None,
        };
        let all = make(&turn.work, library, cancel)?;
        turn.done = Some(all.clone());
        Ok(all)
    }

    pub fn collect(&self, library: &Library, cancel: &CancelToken) -> Result<Collected, String> {
        let all = self.all(library, cancel)?;
        let mut collected = Collected {
            series: vec![(None, self.title.clone())],
            notes: self.notes.clone(),
            ..Collected::default()
        };
        for (i, one) in all.iter().enumerate() {
            collected.pictures.push(Picture {
                source: FrameRef {
                    path: PathBuf::from(format!("computed-{}", self.number)),
                    frame: i as u32,
                },
                header: Arc::clone(&one.frame.header),
                maker: Some(Arc::clone(one) as Arc<dyn FrameMaker>),
                viewport: Viewport::new(1, [1.0; 2]),
                // It is made of all values, and its file has none.
                shutter: None,
                marks: [].into(),
                withheld: 0,
            });
            collected.places.push(Place {
                part: 0,
                place: i,
                key_image: false,
                study: Some(one.study),
            });
            collected.made.push(None);
            collected.drawings.push(Arc::clone(&one.drawings));
        }
        Ok(collected)
    }
}

fn make(work: &[Work], library: &Library, cancel: &CancelToken) -> Result<Vec<Arc<One>>, String> {
    let mut all = Vec::new();
    for work in work {
        if cancel.is_cancelled() {
            return Err("Cancelled.".into());
        }
        let (files, study, words, drawings) = match work {
            Work::Planes(order, drawings) => {
                let words = words(&order.title, &order.marks);
                let (files, study) = planes::painted(order, library, &|| cancel.is_cancelled())?;
                (files, study, words, drawings.as_slice())
            }
            Work::Volume(drawing, series) => {
                let sources = Sources::open(library, *series, drawing.about.top)?;
                let pixels = drawing.bare().map_err(|e| e.to_string())?;
                let named = Named {
                    uid: &volumes::new_uid()?,
                    number: "9300",
                    description: "3D picture",
                };
                let file = volumes::capture(&sources, &pixels, &drawing.about, &named, 1)?;
                let words = words(&drawing.about.kind, &drawing.about.marks);
                (
                    vec![file],
                    sources.study,
                    words,
                    slice::from_ref(&drawing.drawings),
                )
            }
        };
        let mut drawings = drawings.iter();
        for file in files {
            let mut frame = DicomSource::new(true)
                .decode_bytes(file)
                .map_err(|e| e.to_string())?;
            Arc::make_mut(&mut frame.header).joined = Some(Joined {
                how: JoinedHow::Computed,
                words: words.as_str().into(),
            });
            all.push(Arc::new(One {
                frame: Arc::new(frame),
                study,
                drawings: drawings.next().cloned().unwrap_or_default().into(),
            }));
        }
    }
    Ok(all)
}

/// What stands on every picture. "Not for diagnostic use" does already.
fn words(title: &str, marks: &[String]) -> String {
    let mut lines = vec![format!("Computed: {title}")];
    let marks = marks.iter().filter(|m| *m != "Not for diagnostic use");
    lines.extend(marks.map(|m| m.trim_end_matches('.').to_owned()));
    lines.join("\n")
}

/// Shows the page for it.
pub fn hand_on(made: Made, to: To, services: Services) {
    let command = Command::Made(Arc::new(made));
    services.ask(match to {
        To::Paper => Request::To(Kind::Print, command),
        To::Files => Request::To(Kind::Movie, command),
        // Without the page that offers the whole study, which is something else.
        To::Mail => Request::To(Kind::Movie, Command::ForMail(Box::new(command))),
    });
}

/// What can be done with a picture, and which one it is.
pub fn buttons(ui: &mut Ui, what: &str, ready: bool, all: &[To]) -> Option<To> {
    let mut to = None;
    ui.horizontal(|ui| {
        for wish in all {
            let text = match wish {
                To::Paper => "Print\u{2026}",
                To::Mail => "E-mail\u{2026}",
                To::Files => "Export\u{2026}",
            };
            let button = ui.add_enabled(ready, Button::new(text));
            let name = format!("{text} {what}");
            button.widget_info(|| WidgetInfo::labeled(Role::Button, ready, &name));
            if button.on_hover_text(what).clicked() {
                to = Some(*wish);
            }
        }
        ui.label(what);
    });
    to
}
