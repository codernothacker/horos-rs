//! The interactive tour: small cards that say one thing to do in the real windows, with a ring
//! around what they are about. A step is done when the user has done it, whichever way.
//!
//! The chapters are data, see `chapters.rs`. `facts.rs` says what the program shows, `marks.rs`
//! where a control is, `practice.rs` keeps the tour away from the user's studies, and
//! `app/tour.rs` connects it with the program.

mod card;
pub mod chapters;
mod facts;
mod made_up;
mod marks;
pub mod practice;
mod progress;
#[cfg(test)]
mod tests;
mod words;

pub use card::card_place;
pub use chapters::{At, CHAPTERS};
pub use facts::{Facts, Planes, View, Volume};
pub use made_up::Study;
#[cfg(test)]
pub use marks::now as marks_now;
pub use marks::{around, ring, ring_place, seen, seen_at, seen_more, within};
pub use words::Buttons;

use eframe::egui::Context;
use progress::{Progress, Reached};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Instead of the name of a chapter: the list of all of them.
pub const ALL: &str = "all";
/// In the menus.
pub const MENU: &str = "Interactive Tour\u{2026}";
/// So long a step says that it is done, before the next one comes.
const PRAISE: Duration = Duration::from_millis(1300);
/// After that the card offers to go to the window of the step, when the user has left it.
const AWAY: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Hidden,
    /// In the user's own program, once.
    Offer,
    Chapters,
    /// Chapter and step.
    Step(usize, usize),
    /// Stopped by the user, and can go on there.
    Paused(usize, usize),
    End(usize),
}

/// What the program has to do for the tour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    /// Starts it in a window of its own. With a chapter, or with all of them.
    Begin(Option<&'static str>),
    /// Brings to the front what the step is about.
    Go(At),
    /// Closes the window of the tour.
    Close,
}

#[derive(Default)]
pub struct Guide {
    /// This program is the tour, and may open what is in this folder.
    practice: Option<PathBuf>,
    /// None in tests and scripts.
    file: Option<PathBuf>,
    progress: Progress,
    stage: Stage,
    /// How it was when the step began, and what it needs was in front.
    before: Option<Facts>,
    /// What the step needs is not in front any more, since then.
    away: Option<Instant>,
    done: Option<Instant>,
    /// What the windows told about the present step when they were drawn last.
    found: Option<marks::Marks>,
    /// Imports that the tour does itself. Nobody needs a report about them.
    pub quiet: u32,
    pub reports: u32,
    wishes: Vec<Wish>,
}

impl Guide {
    /// In the user's own program.
    pub fn for_user(unattended: bool) -> Self {
        let file = progress::file(unattended);
        Self {
            progress: file.as_deref().map(Progress::load).unwrap_or_default(),
            file,
            ..Self::default()
        }
    }

    /// In the program that is only for the tour.
    pub fn for_practice(studies: PathBuf, chapter: &str, unattended: bool) -> Self {
        let mut guide = Self {
            practice: Some(studies),
            ..Self::for_user(unattended)
        };
        // Whoever is here needs no offer any more, and must not get one from what is saved here.
        guide.progress.offered = true;
        guide.show(chapters::chapter(chapter));
        guide
    }

    /// At a step, with nothing around it.
    #[cfg(test)]
    pub fn at_step(chapter: usize, step: usize) -> Self {
        Self {
            stage: Stage::Step(chapter, step),
            ..Self::default()
        }
    }

    /// The user's own program at its first start, with this file for the progress.
    #[cfg(test)]
    pub fn first_start(file: PathBuf) -> Self {
        Self {
            progress: Progress::load(&file),
            file: Some(file),
            ..Self::default()
        }
    }

    pub fn is_practice(&self) -> bool {
        self.practice.is_some()
    }

    /// The only place that the tour opens files from.
    pub fn studies(&self) -> Option<&PathBuf> {
        self.practice.as_ref()
    }

    /// A chapter where the user has stopped in it, or the list of all.
    pub fn show(&mut self, chapter: Option<usize>) {
        let stage = match chapter {
            Some(chapter) => {
                let step = self.reached(chapter).step;
                let last = CHAPTERS[chapter].steps.len() - 1;
                Stage::Step(chapter, if step > last { 0 } else { step })
            }
            None => Stage::Chapters,
        };
        self.go(stage);
    }

    /// Another start of the tour has ended in favour of this one.
    pub fn called(&mut self) {
        let Some(file) = &self.file else {
            return;
        };
        self.progress.wanted = Progress::load(file).wanted;
        self.show(chapters::chapter(&self.progress.wanted));
    }

    fn reached(&self, chapter: usize) -> Reached {
        let known = self.progress.chapters.get(CHAPTERS[chapter].id);
        known.copied().unwrap_or_default()
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        (self.before, self.away, self.done, self.found) = (None, None, None, None);
        let (chapter, reached) = match stage {
            Stage::Step(chapter, step) => {
                self.wishes.push(Wish::Go(CHAPTERS[chapter].steps[step].at));
                let done = self.reached(chapter).done;
                (chapter, Reached { step, done })
            }
            Stage::End(chapter) => (
                chapter,
                Reached {
                    step: 0,
                    done: true,
                },
            ),
            _ => return,
        };
        let id = CHAPTERS[chapter].id.to_owned();
        self.progress.chapters.insert(id, reached);
        self.save();
    }

    fn save(&self) {
        if let Some(file) = &self.file {
            self.progress.save(file);
        }
    }

    /// The step after this one, or the end of the chapter.
    fn next(&mut self) {
        if let Stage::Step(chapter, step) = self.stage {
            self.go(if step + 1 < CHAPTERS[chapter].steps.len() {
                Stage::Step(chapter, step + 1)
            } else {
                Stage::End(chapter)
            });
        }
    }

    fn back(&mut self) {
        match self.stage {
            Stage::Step(chapter, step) if step > 0 => self.go(Stage::Step(chapter, step - 1)),
            Stage::End(chapter) => self.go(Stage::Step(chapter, CHAPTERS[chapter].steps.len() - 1)),
            _ => {}
        }
    }

    pub fn pause(&mut self) {
        if let Stage::Step(chapter, step) = self.stage {
            self.go(Stage::Paused(chapter, step));
        }
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.stage, Stage::Paused(..))
    }

    pub fn is_at_a_step(&self) -> bool {
        matches!(self.stage, Stage::Step(..))
    }

    /// The offer to a user who has not seen it before. `free` says that nothing else is going on.
    pub fn offer(&mut self, free: bool) {
        if free && self.stage == Stage::Hidden && !self.is_practice() && !self.progress.offered {
            if self.file.is_none() {
                return;
            }
            self.offer_now();
        }
    }

    /// Also for the flow. It is not offered again, whatever the user answers.
    pub fn offer_now(&mut self) {
        self.stage = Stage::Offer;
        self.progress.offered = true;
        if let Some(file) = &self.file {
            // The tour may have written into it since the start of this program.
            let new = Progress {
                offered: true,
                ..Progress::load(file)
            };
            new.save(file);
        }
    }

    /// Before the windows are drawn: looks whether the step is done, and says what to do.
    pub fn logic(&mut self, facts: &Facts, ctx: &Context) -> Vec<Wish> {
        let Stage::Step(chapter, step) = self.stage else {
            marks::begin(None);
            return std::mem::take(&mut self.wishes);
        };
        let what = &CHAPTERS[chapter].steps[step];
        let target = what.target.filter(|_| self.done.is_none());
        let found = marks::begin(target);
        self.found = Some(found).filter(|f| f.target == target);
        if self.found.is_none() {
            // The windows have not been drawn since the step began.
            ctx.request_repaint();
        }
        if let Some(done) = self.done {
            match PRAISE.checked_sub(done.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.next(),
            }
            return std::mem::take(&mut self.wishes);
        }
        let there = facts.is_at(what.at) && facts.ready;
        match &mut self.before {
            Some(before) => {
                // On another image there are other ROIs, and none of them was drawn just now.
                if let (Some(a), Some(b)) = (&mut before.view, &facts.view)
                    && a.on != b.on
                {
                    (a.on, a.shapes) = (b.on.clone(), b.shapes.clone());
                }
                if !facts.works && (what.done)(before, facts) {
                    self.done = Some(Instant::now());
                    self.away = None;
                    ctx.request_repaint();
                }
            }
            None if there && !facts.works => self.before = Some(facts.clone()),
            None => {}
        }
        if there {
            self.away = None;
        } else if self.done.is_none() {
            let since = *self.away.get_or_insert_with(Instant::now);
            if let Some(left) = AWAY.checked_sub(since.elapsed()) {
                ctx.request_repaint_after(left);
            }
        }
        std::mem::take(&mut self.wishes)
    }

    fn is_away(&self) -> bool {
        self.away.is_some_and(|a| a.elapsed() >= AWAY)
    }

    /// For the flow: chapter, step, and whether it is done.
    pub fn place(&self) -> Option<(&'static str, usize, bool)> {
        match self.stage {
            Stage::Step(chapter, step) => Some((CHAPTERS[chapter].id, step, self.done.is_some())),
            Stage::End(chapter) => {
                Some((CHAPTERS[chapter].id, CHAPTERS[chapter].steps.len(), true))
            }
            _ => None,
        }
    }

    /// The user can begin with the present step.
    pub fn is_waiting(&self) -> bool {
        self.before.is_some() && self.done.is_none()
    }
}
