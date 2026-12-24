//! Work for other threads and what comes back.

use super::{Answer, Browser, decide, delete, dialog::Dialog};
use crate::tasks::{Bus, Message, Services};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use viewer_library::{
    Album, AlbumId, Conflict, ConflictId, Differences, Library, QuarantineEntry, Replaced, Result,
    StudyId, StudyQuery, StudyRow,
};

/// One call of the library, or several that belong together.
pub struct Job {
    /// It may take long, so it gets a thread of its own, and searching goes on.
    long: bool,
    run: Box<dyn FnOnce(&Library) -> Done + Send>,
}

pub enum Done {
    /// Something was changed, or could not be: then with the reason.
    Changed(Option<String>),
    AlbumMade(std::result::Result<AlbumId, String>),
    /// Studies of a part of the list, for the selection.
    Range {
        generation: u64,
        add: bool,
        result: std::result::Result<Vec<StudyId>, String>,
    },
    /// Where every study of the list is now.
    Places {
        generation: u64,
        result: std::result::Result<HashMap<StudyId, u32>, String>,
    },
    /// The studies that a dialog is about.
    Facts {
        ticket: u64,
        result: std::result::Result<delete::Facts, String>,
    },
    /// Number of studies that a filter finds.
    Count {
        ticket: u64,
        result: std::result::Result<u32, String>,
    },
    Differences(ConflictId, std::result::Result<Differences, String>),
    Replaced(std::result::Result<Replaced, String>),
    /// A conflict or a quarantined file was deleted.
    Decided(std::result::Result<(), String>),
    Proposed {
        ticket: u64,
        result: std::result::Result<Vec<super::autoclean::Candidate>, String>,
    },
    Deleted(delete::Outcome),
}

/// What is shown around the list.
#[derive(Default, PartialEq)]
pub struct Overview {
    pub albums: Vec<Album>,
    pub modalities: Vec<String>,
    pub conflicts: Vec<Clash>,
    pub quarantine: Vec<Quarantined>,
}

/// A conflict with the study it belongs to.
#[derive(PartialEq)]
pub struct Clash {
    pub conflict: Conflict,
    pub study: Option<StudyRow>,
}

#[derive(PartialEq)]
pub struct Quarantined {
    pub entry: QuarantineEntry,
    /// `None` when the file is gone.
    pub size: Option<u64>,
}

impl Overview {
    pub fn read(library: &Library) -> Result<Self> {
        let mut studies: HashMap<StudyId, Option<StudyRow>> = HashMap::new();
        let mut conflicts = Vec::new();
        for conflict in library.conflicts()? {
            let study = match studies.get(&conflict.study) {
                Some(study) => study.clone(),
                None => {
                    let study = library.study(conflict.study)?;
                    studies.insert(conflict.study, study.clone());
                    study
                }
            };
            conflicts.push(Clash { conflict, study });
        }
        let quarantine = library.quarantined()?.into_iter().map(|entry| {
            let size = std::fs::metadata(&entry.path).ok().map(|m| m.len());
            Quarantined { entry, size }
        });
        Ok(Self {
            albums: library.albums()?,
            modalities: library.modalities()?,
            conflicts,
            quarantine: quarantine.collect(),
        })
    }

    pub fn album(&self, id: AlbumId) -> Option<&Album> {
        self.albums.iter().find(|a| a.id == id)
    }

    /// Files that wait for the user.
    pub fn undecided(&self) -> usize {
        self.conflicts.len() + self.quarantine.len()
    }
}

impl Browser {
    pub(super) fn short(&mut self, run: impl FnOnce(&Library) -> Done + Send + 'static) {
        let run = Box::new(run);
        self.jobs.push(Job { long: false, run });
    }

    pub(super) fn long(&mut self, run: impl FnOnce(&Library) -> Done + Send + 'static) {
        let run = Box::new(run);
        self.jobs.push(Job { long: true, run });
    }

    pub(super) fn start_jobs(&mut self, services: Services) {
        for job in std::mem::take(&mut self.jobs) {
            self.running += 1;
            let library = services.library.clone();
            let work = move |bus: &Bus| {
                let done = catch_unwind(AssertUnwindSafe(|| (job.run)(&library)));
                // The list is read again then, and shows what has happened.
                let done = done.unwrap_or_else(|_| {
                    Done::Changed(Some("An error in the program stopped this work.".into()))
                });
                bus.send(Message::Browser(Answer::Done(Box::new(done))));
            };
            if !job.long {
                services.tasks.query(work);
            } else if let Err(e) = services.tasks.detached("library-work", work) {
                self.running -= 1;
                self.done(Done::Changed(Some(e)));
            }
        }
    }

    pub(super) fn next_ticket(&mut self) -> u64 {
        self.ticket += 1;
        self.ticket
    }

    pub(super) fn done(&mut self, done: Done) {
        match done {
            Done::Changed(problem) => {
                if let Some(problem) = problem {
                    self.stop_waiting();
                    self.say(problem, true);
                }
                self.refresh();
            }
            Done::AlbumMade(result) => {
                if let Err(e) = result {
                    self.say(format!("The album was not made: {e}"), true);
                }
                self.refresh();
            }
            Done::Range {
                generation,
                add,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(ids) => self.selection.range(ids, add),
                    Err(e) => self.say(format!("The studies were not selected: {e}"), true),
                }
            }
            Done::Places { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.locating = false;
                match result {
                    Ok(places) => self.selection.follow(|id| places.get(&id).copied()),
                    Err(e) => {
                        self.selection.clear();
                        self.say(format!("Nothing is selected any more: {e}"), true);
                    }
                }
                self.show_series_of_focus();
            }
            Done::Facts { ticket, result } => {
                if ticket != self.ticket {
                    return;
                }
                match &mut self.dialog {
                    Some(Dialog::Delete(d)) => d.facts = Some(result),
                    Some(Dialog::Comment(c)) => c.arrived(result),
                    _ => {}
                }
            }
            Done::Count { ticket, result } => {
                if ticket == self.ticket
                    && let Some(Dialog::Smart(s)) = &mut self.dialog
                {
                    s.count = Some(result);
                }
            }
            Done::Differences(id, result) => {
                if let Some(Dialog::Decide(d)) = &mut self.dialog {
                    d.arrived(id, result);
                }
            }
            Done::Replaced(result) => {
                self.stop_waiting();
                match result {
                    Ok(replaced) => {
                        self.outbox
                            .push(super::Request::StudyChanged(replaced.study));
                        self.forget_pictures = true;
                        self.say(decide::replaced(&replaced), false);
                    }
                    Err(e) => self.say(format!("The other file is not used: {e}"), true),
                }
                self.refresh();
            }
            Done::Decided(result) => {
                self.stop_waiting();
                if let Err(e) = result {
                    self.say(format!("The file was not deleted: {e}"), true);
                }
                self.refresh();
            }
            Done::Proposed { ticket, result } => {
                if ticket == self.ticket
                    && let Some(Dialog::Clean(c)) = &mut self.dialog
                {
                    c.found = Some(result);
                }
            }
            Done::Deleted(outcome) => self.deleted(outcome),
        }
    }

    /// A dialog can be used again, whatever became of its work.
    fn stop_waiting(&mut self) {
        self.deleting = None;
        if let Some(Dialog::Decide(d)) = &mut self.dialog {
            d.free();
        }
    }

    /// Asks where the selected studies are now.
    pub(super) fn locate(&mut self) {
        self.locating = true;
        let (query, generation) = (self.whole_query(), self.generation);
        self.long(move |library| {
            let page = library.studies(&query).map_err(|e| e.to_string());
            let places = page.map(|p| p.rows.iter().map(|r| r.id).zip(0..).collect());
            Done::Places {
                generation,
                result: places,
            }
        });
    }

    pub(super) fn whole_query(&self) -> StudyQuery {
        StudyQuery {
            offset: 0,
            limit: None,
            ..self.query.clone()
        }
    }
}
