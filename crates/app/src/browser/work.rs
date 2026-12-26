//! Work for other threads and what comes back.

use super::{Answer, Browser, decide, delete, dialog::Dialog};
use crate::tasks::{Bus, Message, Services, lock};
use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use viewer_dicom_core::RawPreview;
use viewer_library::{
    Album, AlbumId, Conflict, ConflictId, Differences, Library, QuarantineEntry, RecodeReport,
    Replaced, Result, StudyId, StudyPart, StudyQuery, StudyRow, StudySort,
};
use viewer_media::Unsuitable;
use viewer_migrate::AlbumComing;

type Run = Box<dyn FnOnce(&Library) -> Done + Send>;

/// One call of the library, or several that belong together.
pub enum Job {
    /// A short query. They run one after the other, with those of the list.
    Short(Run),
    /// A query that may take long. It gets a thread of its own, so that searching goes on.
    Long(Run),
    /// Changes the library. It may have to wait for an import or for another change, so it
    /// is not run with the queries. Changes are made in the order in which they were asked for.
    Change(Run),
}

/// Changes that wait for their turn.
#[derive(Clone, Default)]
pub struct Changes {
    waiting: Arc<Mutex<VecDeque<Run>>>,
    turn: Arc<Mutex<()>>,
}

impl Changes {
    /// None waits or runs.
    pub fn is_empty(&self) -> bool {
        lock(&self.waiting).is_empty() && self.turn.try_lock().is_ok()
    }

    /// Runs the one that has waited longest. Each thread does this once, so nobody is left.
    fn next(&self, library: &Library) -> Done {
        let _turn = lock(&self.turn);
        let run = lock(&self.waiting).pop_front();
        run.map_or(Done::Changed(None), |run| finish(run, library))
    }
}

/// An error in the program ends the work, not the thread. The list is read again then, and
/// shows what has happened.
fn finish(run: Run, library: &Library) -> Done {
    let done = catch_unwind(AssertUnwindSafe(|| run(library)));
    done.unwrap_or_else(|_| {
        Done::Changed(Some("An error in the program stopped this work.".into()))
    })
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
    /// Where one study is, if it is in the list.
    Found {
        generation: u64,
        study: StudyId,
        place: std::result::Result<Option<u32>, String>,
    },
    /// The first study whose patient has the name that was typed.
    Named {
        generation: u64,
        ticket: u64,
        result: std::result::Result<Option<(u32, StudyId)>, String>,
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
    /// What was merged into the study of a dialog.
    Parts {
        ticket: u64,
        result: std::result::Result<Vec<StudyPart>, String>,
    },
    /// Studies were merged into this one or taken out of it, or why not.
    Merged {
        study: StudyId,
        result: std::result::Result<(), String>,
    },
    /// For the question whether patients are one.
    Persons {
        ticket: u64,
        result: std::result::Result<super::persons::Persons, String>,
    },
    /// Patients are one now, or alone again, or why not.
    Joined(std::result::Result<(), String>),
    /// Files were compressed or decompressed, or why not.
    Packed(std::result::Result<RecodeReport<Unsuitable>, String>),
    /// What a file with albums would add. `None` when none was chosen.
    AlbumsRead(Option<std::result::Result<Vec<AlbumComing>, String>>),
    /// What to say about it. `None` when no name was chosen.
    AlbumsSaved(Option<std::result::Result<String, String>>),
    /// The list was saved as text, with so many studies. `None` when no name was chosen.
    ListSaved(Option<std::result::Result<usize, String>>),
    /// To be imported as raw data.
    RawFile(Option<PathBuf>),
    /// To be imported as files that are no DICOM files.
    FormatsFiles(Vec<PathBuf>),
    /// How many were asked for, and what is in them.
    FormatsOpened(usize, super::formats::Opened),
    /// What the files of the selected study say about it.
    FormatsStudy(StudyId, Box<super::formats::Said>),
    /// `None` when another one is wanted meanwhile.
    FormatsPicture(Option<std::result::Result<RawPreview, String>>),
    RawPicture(std::result::Result<RawPreview, String>),
    /// See [`super::incoming`].
    CameIn(Option<std::result::Result<PathBuf, String>>),
    /// Windows asks for a program for an attached file.
    PaperAsked,
    /// An attached file was opened or saved, or why not.
    Paper(Option<String>),
}

/// In the menu with the studies that were opened last.
const RECENT: u32 = 20;

/// What is shown around the list.
#[derive(Default, PartialEq)]
pub struct Overview {
    pub albums: Vec<Album>,
    pub modalities: Vec<String>,
    /// The studies that were opened last.
    pub recent: Vec<StudyRow>,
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
        let recent = StudyQuery {
            sort: StudySort::DateOpened,
            descending: true,
            limit: Some(RECENT),
            ..Default::default()
        };
        let mut recent = library.studies(&recent)?.rows;
        recent.retain(|r| r.date_opened.is_some());
        Ok(Self {
            recent,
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
        self.jobs.push(Job::Short(Box::new(run)));
    }

    pub(super) fn long(&mut self, run: impl FnOnce(&Library) -> Done + Send + 'static) {
        self.jobs.push(Job::Long(Box::new(run)));
    }

    pub(super) fn change(&mut self, run: impl FnOnce(&Library) -> Done + Send + 'static) {
        self.jobs.push(Job::Change(Box::new(run)));
    }

    pub(super) fn start_jobs(&mut self, services: Services) {
        for job in std::mem::take(&mut self.jobs) {
            self.running += 1;
            let library = services.library.clone();
            let send = |bus: &Bus, done| {
                bus.send(Message::Browser(Answer::Done(Box::new(done))));
            };
            let started = match job {
                Job::Short(run) => {
                    services
                        .tasks
                        .query(move |bus: &Bus| send(bus, finish(run, &library)));
                    Ok(())
                }
                Job::Long(run) => services
                    .tasks
                    .detached("library-query", move |bus| send(bus, finish(run, &library))),
                Job::Change(run) => {
                    let changes = self.changes.clone();
                    lock(&changes.waiting).push_back(run);
                    let started = services.tasks.detached("library-change", move |bus| {
                        send(bus, changes.next(&library))
                    });
                    if started.is_err() {
                        lock(&self.changes.waiting).pop_back();
                    }
                    started
                }
            };
            if let Err(e) = started {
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
                    Ok(places) => {
                        self.selection.follow(|id| places.get(&id).copied());
                        self.outline.follow(false, |id| places.get(&id).copied());
                    }
                    Err(e) => {
                        self.selection.clear();
                        self.outline.follow(false, |_| None);
                        self.say(format!("Nothing is selected any more: {e}"), true);
                    }
                }
                self.show_series_of_focus();
            }
            Done::Named {
                generation,
                ticket,
                result,
            } => self.name_found(generation, ticket, result),
            Done::Found {
                generation,
                study,
                place,
            } => self.place_answer(generation, study, place.unwrap_or(None)),
            Done::Facts { ticket, result } => {
                if ticket != self.ticket {
                    return;
                }
                match &mut self.dialog {
                    Some(Dialog::Delete(d)) => d.facts = Some(result),
                    Some(Dialog::Comment(c)) => c.arrived(result),
                    Some(Dialog::Merge(m)) => m.arrived(result),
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
            Done::Parts { ticket, result } => {
                if ticket == self.ticket
                    && let Some(Dialog::Parts(p)) = &mut self.dialog
                {
                    p.arrived(result);
                }
            }
            Done::Merged { study, result } => self.merged_now(study, result),
            Done::Persons { ticket, result } => {
                if ticket == self.ticket
                    && let Some(Dialog::Persons(p)) = &mut self.dialog
                {
                    p.arrived(result);
                }
            }
            Done::Joined(result) => self.joined_now(result),
            Done::Packed(report) => self.packed(report),
            Done::AlbumsRead(coming) => self.albums_read(coming),
            Done::AlbumsSaved(done) => self.albums_saved(done),
            Done::ListSaved(done) => self.list_saved(done),
            Done::RawFile(None) => {}
            Done::RawFile(Some(path)) if self.dialog.is_none() => self.open_raw(path),
            Done::RawFile(Some(_)) => {
                self.say(
                    "Another question is open. Please import the file again.",
                    true,
                );
            }
            Done::RawPicture(picture) => self.raw_picture = Some(picture),
            Done::FormatsFiles(paths) => self.open_formats(paths),
            Done::FormatsOpened(asked, opened) => self.formats_opened(asked, opened),
            Done::FormatsStudy(study, said) => self.formats_study(study, *said),
            Done::FormatsPicture(picture) => self.formats_picture = Some(picture),
            Done::CameIn(result) => self.came_in(result),
            Done::Paper(None) => {}
            Done::PaperAsked => self.say(crate::shell::ASKS, false),
            Done::Paper(Some(why)) => self.say(format!("The attached file: {why}"), true),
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
        let wanted = self.selection.all();
        self.long(move |library| {
            let page = library.studies(&query).map_err(|e| e.to_string());
            let places = page.map(|p| {
                let mut places = p.rows.iter().map(|r| r.id).zip(0..).collect();
                if query.one_of_each_patient {
                    Self::places_of_patients(library, &p.rows, &wanted, &mut places);
                }
                places
            });
            Done::Places {
                generation,
                result: places,
            }
        });
    }

    pub fn whole_query(&self) -> StudyQuery {
        StudyQuery {
            offset: 0,
            limit: None,
            ..self.asked()
        }
    }
}
