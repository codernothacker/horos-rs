//! Searches that repeat, and the studies of a patient on other nodes, with a made-up archive.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::peer::*;
use super::*;

/// What the archive says about a study, and what it sends.
#[derive(Clone)]
struct Held {
    study: u32,
    announced: u32,
    sends: u32,
    name: &'static str,
    id: &'static str,
    born: &'static str,
    date: &'static str,
    kinds: &'static str,
    /// It sends the images of this study instead.
    instead: Option<u32>,
    /// These images have another patient ID in their files.
    strays: &'static [u32],
    /// Name, ID and birth date in its answers, when they are not those of its files.
    says: Option<[&'static str; 3]>,
    status: u16,
}

fn held(study: u32, images: u32) -> Held {
    Held {
        study,
        announced: images,
        sends: images,
        name: "Doe^Jane",
        id: "P1",
        born: "19700131",
        date: "20260110",
        kinds: "CT",
        instead: None,
        strays: &[],
        says: None,
        status: 0,
    }
}

#[derive(Default)]
struct Archive {
    held: Mutex<Vec<Held>>,
    queries: Mutex<Vec<InMemDicomObject>>,
    gets: Mutex<Vec<String>>,
    refuse: AtomicBool,
    /// Every answer has one image more.
    grows: AtomicBool,
    /// Between two images.
    delay: Mutex<Duration>,
    at_once: AtomicUsize,
    most_at_once: AtomicUsize,
}

fn text(object: &InMemDicomObject, tag: Tag) -> String {
    crate::values::text(object, tag)
}

impl Archive {
    fn new(held: &[Held]) -> (Arc<Self>, u16) {
        let archive = Arc::new(Self {
            held: Mutex::new(held.to_vec()),
            ..Self::default()
        });
        let own = archive.clone();
        let port = serve(move |peer| {
            while let Some((field, context, id)) = peer.request() {
                match field {
                    FIND => own.find(peer, context, id),
                    GET => own.send(peer, context, &id),
                    _ => return,
                }
            }
        });
        (archive, port)
    }

    fn find(&self, peer: &mut Peer, context: u8, id: InMemDicomObject) {
        let (wanted, name) = (text(&id, tags::PATIENT_ID), text(&id, tags::PATIENT_NAME));
        self.queries.lock().unwrap().push(id);
        if self.refuse.load(Ordering::SeqCst) {
            return peer.respond(context, FIND, 0xA700, None, false);
        }
        let more = u32::from(self.grows.load(Ordering::SeqCst));
        let mut held = self.held.lock().unwrap();
        held.iter_mut().for_each(|h| h.announced += more);
        let rows: Vec<_> = held.iter().map(row).collect();
        drop(held);
        let suits = |r: &InMemDicomObject| {
            let start = name.trim_end_matches('*');
            (wanted.is_empty() || text(r, tags::PATIENT_ID) == wanted)
                && text(r, tags::PATIENT_NAME).starts_with(start)
        };
        let rows: Vec<_> = rows.into_iter().filter(suits).collect();
        peer.matches(context, &rows);
        peer.respond(context, FIND, 0, None, false);
    }

    fn send(&self, peer: &mut Peer, context: u8, id: &InMemDicomObject) {
        let uid = text(id, tags::STUDY_INSTANCE_UID);
        self.gets.lock().unwrap().push(uid.clone());
        let now = self.at_once.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_at_once.fetch_max(now, Ordering::SeqCst);
        let held = self.held.lock().unwrap().clone();
        let held = held.iter().find(|h| study_uid(h.study) == uid).unwrap();
        for image in 1..=held.sends {
            std::thread::sleep(*self.delay.lock().unwrap());
            if peer.store(&image_of(held, image)).is_none() {
                break;
            }
        }
        self.at_once.fetch_sub(1, Ordering::SeqCst);
        let counts = [0, held.sends as u16, 0, 0];
        peer.respond(context, GET, held.status, Some(counts), false);
    }

    fn asked(&self) -> usize {
        self.queries.lock().unwrap().len()
    }

    fn sent(&self) -> Vec<String> {
        self.gets.lock().unwrap().clone()
    }

    /// Waits until it was asked again so many times.
    fn rounds(&self, more: usize) {
        let from = self.asked();
        wait_for("more queries", || self.asked() >= from + more);
    }
}

fn image_of(held: &Held, image: u32) -> InMemDicomObject {
    let mut object = slice(held.instead.unwrap_or(held.study), 1, image);
    set(&mut object, tags::PATIENT_NAME, VR::PN, held.name);
    let id = if held.strays.contains(&image) {
        "P2"
    } else {
        held.id
    };
    set(&mut object, tags::PATIENT_ID, VR::LO, id);
    set(&mut object, tags::PATIENT_BIRTH_DATE, VR::DA, held.born);
    object
}

fn row(h: &Held) -> InMemDicomObject {
    let [name, id, born] = h.says.unwrap_or([h.name, h.id, h.born]);
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::STUDY_DATE, VR::DA, h.date),
        DataElement::new(tags::STUDY_TIME, VR::TM, format!("10{:02}00", h.study % 60)),
        DataElement::new(tags::MODALITIES_IN_STUDY, VR::CS, h.kinds),
        DataElement::new(tags::PATIENT_NAME, VR::PN, name),
        DataElement::new(tags::PATIENT_ID, VR::LO, id),
        DataElement::new(tags::PATIENT_BIRTH_DATE, VR::DA, born),
        DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, study_uid(h.study)),
        DataElement::new(
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
            VR::IS,
            h.announced.to_string(),
        ),
    ])
}

fn config(nodes: &[NodeId]) -> AutoConfig {
    AutoConfig {
        name: "new".into(),
        enabled: true,
        nodes: nodes.to_vec(),
        every: Duration::from_millis(40),
        retrieve: true,
        ..AutoConfig::default()
    }
}

fn state(side: &Side) -> AutoState {
    side.service.auto_searches().remove(0).state
}

fn found(side: &Side, study: u32) -> Option<Found> {
    let found = state(side).found.into_iter();
    let mut found = found.filter(|f| f.study.study_instance_uid == study_uid(study));
    found.next().map(|f| f.state)
}

#[test]
fn new_studies_come_once_and_complete_ones_are_left_alone() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let images = [1, 2].map(|i| {
        let object = image_of(&held(1, 2), i);
        write(dir.path(), &i.to_string(), &object, EXPLICIT)
    });
    side.import(&images);
    let (archive, port) = Archive::new(&[held(1, 2), held(2, 3)]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("study 2", || found(&side, 2) == Some(Found::Here));
    archive.rounds(4);
    // The next day the node has one more.
    archive.held.lock().unwrap().push(held(3, 1));
    wait_for("study 3", || found(&side, 3) == Some(Found::Here));
    archive.rounds(3);
    assert_eq!(archive.sent(), [study_uid(2), study_uid(3)]);
    assert_eq!(side.image_count(), 6);
    // What was here before is not news.
    assert_eq!(found(&side, 1), None);
    let state = state(&side);
    assert_eq!((state.new, state.problem), (2, None));
    assert_eq!(state.nodes[0].answer, Some((3, QueryEnd::Complete)));
    let day = text(&archive.queries.lock().unwrap()[0], tags::STUDY_DATE);
    assert!(day.len() == 9 && day.ends_with('-'), "{day}");
}

#[test]
fn a_node_that_ignores_a_condition_gives_nothing_that_is_fetched() {
    let side = Side::new();
    let older = Held {
        born: "19600101",
        ..held(2, 1)
    };
    let (archive, port) = Archive::new(&[held(1, 1), older]);
    let node = side.node("archive", port, "ARCHIVE");
    let mut config = config(&[node]);
    config.search.referring_physician = "kumar".into();
    let id = side.service.add_auto(&config).unwrap();
    archive.rounds(3);
    let not_checked = Some((0, QueryEnd::Failed(Reason::NotChecked)));
    assert_eq!(state(&side).nodes[0].answer, not_checked);
    // It is asked as often as before.
    assert_eq!(state(&side).nodes[0].failures, 0);
    assert_eq!((state(&side).found, archive.sent()), (vec![], vec![]));
    // This one is not checked either, but the answers have the birth date.
    config.search.referring_physician.clear();
    config.search.birth_date = Some("19700131".into());
    side.service.update_auto(id, &config).unwrap();
    wait_for("study 1", || found(&side, 1) == Some(Found::Here));
    archive.rounds(2);
    assert_eq!(archive.sent(), [study_uid(1)]);
    assert_eq!(found(&side, 2), None);
}

#[test]
fn listing_fetches_nothing_and_off_asks_nothing() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[held(1, 1)]);
    let node = side.node("archive", port, "ARCHIVE");
    let mut listing = config(&[node]);
    (listing.enabled, listing.retrieve) = (false, false);
    let id = side.service.add_auto(&listing).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((archive.asked(), state(&side).next), (0, None));
    // Once, by hand.
    side.service.run_auto_now(id).unwrap();
    wait_for("the list", || found(&side, 1) == Some(Found::Listed));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(archive.asked(), 1);

    listing.enabled = true;
    side.service.update_auto(id, &listing).unwrap();
    archive.rounds(3);
    assert!(archive.sent().is_empty());
    side.service.pause_auto(true).unwrap();
    wait_for("the end", || !state(&side).running);
    let asked = archive.asked();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((archive.asked(), state(&side).next), (asked, None));

    // The pause and the search are still there after a restart.
    let side = side.restart();
    assert!(side.service.auto_paused());
    assert_eq!(side.service.auto_searches()[0].config, listing);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(archive.asked(), asked);
    side.service.pause_auto(false).unwrap();
    archive.rounds(2);
    side.service.remove_auto(id).unwrap();
    assert!(side.service.auto_searches().is_empty());
}

#[test]
fn a_deleted_study_stays_deleted_also_after_a_restart() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[held(1, 2)]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    archive.rounds(2);
    let side = side.restart();
    let studies: Vec<StudyId> = side.studies().iter().map(|s| s.id).collect();
    side.service.pause_auto(true).unwrap();
    side.library.delete_studies(&studies).unwrap();
    side.service.pause_auto(false).unwrap();
    wait_for("the note", || found(&side, 1) == Some(Found::Removed));
    archive.rounds(3);
    assert_eq!(archive.sent().len(), 1);
    assert_eq!(side.image_count(), 0);
    // Neither when more of it is made.
    archive.held.lock().unwrap()[0] = held(1, 3);
    archive.rounds(3);
    assert_eq!(found(&side, 1), Some(Found::Removed));
    assert_eq!((archive.sent().len(), side.image_count()), (1, 0));
}

/// Waits until a study is given up, and then a while longer.
fn given_up(side: &Side, archive: &Archive) -> Reason {
    let why = std::cell::Cell::new(Reason::Internal);
    wait_for("the last attempt", || match found(side, 1) {
        Some(Found::Failed {
            reason,
            again: None,
        }) => {
            why.set(reason);
            true
        }
        _ => false,
    });
    archive.rounds(4);
    why.get()
}

#[test]
fn another_study_is_not_the_one_that_was_asked_for() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        instead: Some(7),
        ..held(1, 2)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    assert_eq!(given_up(&side, &archive), Reason::NothingFound);
    assert_eq!(archive.sent().len(), 5);
    let rows = side.studies();
    let uids: Vec<_> = rows.iter().map(|r| r.study_instance_uid.clone()).collect();
    assert_eq!(uids, [Some(study_uid(7))]);
}

#[test]
fn a_node_that_stops_by_itself_has_failed() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        sends: 1,
        status: 0xFE00,
        ..held(1, 2)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    assert_eq!(given_up(&side, &archive), Reason::Answer(0xFE00));
    assert_eq!(archive.sent().len(), 5);
}

#[test]
fn a_study_that_always_changes_is_given_up_too() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        sends: 0,
        ..held(1, 2)
    }]);
    archive.grows.store(true, Ordering::SeqCst);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    given_up(&side, &archive);
    assert_eq!(archive.sent().len(), 20);
}

#[test]
fn the_same_uid_with_another_patient_is_another_study() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let old = side.import(&write_study(dir.path(), 1, 2));
    let (archive, port) = Archive::new(&[held(1, 2)]);
    let node = side.node("archive", port, "ARCHIVE");
    let ask = || {
        let job = side.service.query(&[node], &StudySearch::default());
        match job.unwrap().events.recv() {
            Ok(QueryEvent::Study(_, row)) => *row,
            other => panic!("{other:?}"),
        }
    };
    let row = ask();
    assert_eq!((row.local, row.other_patient), (None, true));
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    archive.rounds(3);
    assert_eq!(archive.sent().len(), 1);
    let row = ask();
    let local = row.local.unwrap();
    assert!(local.study != old && row.other_patient && !local.differs);
    assert_eq!((local.images, local.complete), (2, Some(true)));
    let names: Vec<_> = side.studies().into_iter().map(|r| r.patient_name).collect();
    assert_eq!(names.len(), 2);
}

/// The files name somebody else than the archive does. Once is enough to know that.
#[test]
fn a_study_that_is_filed_under_another_patient_comes_once() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        says: Some(["Roe^Richard", "P9", "19500101"]),
        ..held(1, 2)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    let id = side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the note", || found(&side, 1) == Some(Found::OtherPatient));
    archive.rounds(3);
    // Neither when the archive has another number of images, nor by hand or after a restart.
    archive.held.lock().unwrap()[0].announced = 3;
    archive.rounds(2);
    side.service.run_auto_now(id).unwrap();
    archive.rounds(2);
    let side = side.restart();
    archive.rounds(2);
    wait_for("the note", || found(&side, 1) == Some(Found::OtherPatient));
    assert_eq!(archive.sent().len(), 1);
    assert_eq!(side.image_count(), 2);
}

/// The archive has corrected the name and leaves the birth date out.
#[test]
fn another_spelling_is_the_same_study() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        name: "Müller^Jane",
        says: Some(["Mueller^Jane^Mary", "P1", ""]),
        ..held(1, 2)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    archive.rounds(3);
    assert_eq!(archive.sent().len(), 1);
    let job = side.service.query(&[node], &StudySearch::default());
    let row = match job.unwrap().events.recv() {
        Ok(QueryEvent::Study(_, row)) => *row,
        other => panic!("{other:?}"),
    };
    let local = row.local.unwrap();
    assert!(local.is_sure() && local.images == 2 && !row.other_patient);
}

/// Imports these images as if they had come from the archive.
fn bring(side: &Side, held: &Held, images: std::ops::RangeInclusive<u32>) -> StudyId {
    let dir = tempfile::tempdir().unwrap();
    let one = |i: u32| write(dir.path(), &i.to_string(), &image_of(held, i), EXPLICIT);
    side.import(&images.map(one).collect::<Vec<_>>())
}

/// Most of the images are here, but with another ID. That is no reason not to fetch them.
#[test]
fn what_is_filed_with_another_id_does_not_make_a_study_complete() {
    let side = Side::new();
    let own = bring(&side, &held(1, 4), 1..=1);
    let other = Held {
        id: "P2",
        ..held(1, 4)
    };
    assert_ne!(bring(&side, &other, 2..=4), own);
    let (archive, port) = Archive::new(&[held(1, 4)]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    archive.rounds(2);
    assert_eq!(archive.sent().len(), 1);
    let row = side.library.study(own).unwrap().unwrap();
    assert_eq!(row.image_count, 4);
}

/// The same images under two spellings are not twice as many.
#[test]
fn images_that_are_here_twice_count_once() {
    let side = Side::new();
    let other = Held {
        name: "Doe^Jane^Mary",
        ..held(1, 4)
    };
    assert_ne!(
        bring(&side, &held(1, 4), 1..=2),
        bring(&side, &other, 1..=2)
    );
    let (archive, port) = Archive::new(&[held(1, 4)]);
    let node = side.node("archive", port, "ARCHIVE");
    let job = side.service.query(&[node], &StudySearch::default());
    let row = match job.unwrap().events.recv() {
        Ok(QueryEvent::Study(_, row)) => *row,
        other => panic!("{other:?}"),
    };
    let local = row.local.unwrap();
    assert_eq!((local.images, local.complete), (2, Some(false)));
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    assert_eq!(archive.sent().len(), 1);
}

/// Everything is here, with another ID: that is said, and nothing is fetched by itself.
#[test]
fn a_study_with_another_id_is_listed() {
    let side = Side::new();
    let study = bring(&side, &held(1, 2), 1..=2);
    let (archive, port) = Archive::new(&[Held {
        id: "P2",
        ..held(1, 2)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    wait_for("the study", || found(&side, 1) == Some(Found::Here));
    let local = state(&side).found[0].study.local.unwrap();
    assert_eq!((local.study, local.is_sure()), (study, false));
    archive.rounds(2);
    assert_eq!(archive.sent().len(), 0);
}

/// The images of a study, of which the second and the fifth have another patient ID.
fn with_strays(images: u32) -> Held {
    Held {
        strays: &[2, 5],
        ..held(1, images)
    }
}

/// Waits until this much was fetched and is here, and looks whether that is all.
fn settled(side: &Side, archive: &Archive, times: usize, images: u32) {
    wait_for("the images", || {
        archive.sent().len() >= times && side.image_count() == images
    });
    wait_for("the note", || found(side, 1) == Some(Found::OtherPatient));
    archive.rounds(4);
    assert_eq!(found(side, 1), Some(Found::OtherPatient));
    assert_eq!((archive.sent().len(), side.image_count()), (times, images));
}

/// A part of a study is filed with another patient, and more of it is made again and again.
#[test]
fn what_is_added_to_a_partly_misfiled_study_comes_too() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[with_strays(5)]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    settled(&side, &archive, 1, 5);
    for (times, images) in [(2, 6), (3, 8), (4, 9)] {
        archive.held.lock().unwrap()[0] = with_strays(images);
        settled(&side, &archive, times, images);
    }
    let side = side.restart();
    archive.rounds(3);
    settled(&side, &archive, 4, 9);
    // One that never comes is given up, and does not hold up what comes later.
    archive.held.lock().unwrap()[0].announced = 10;
    assert_eq!(given_up(&side, &archive), Reason::CountsDisagree);
    assert_eq!(archive.sent().len(), 9);
    archive.held.lock().unwrap()[0] = with_strays(11);
    settled(&side, &archive, 10, 11);
}

/// Then it is no longer true that all of it is here.
#[test]
fn a_partly_misfiled_study_comes_again_when_the_other_copy_was_deleted() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[with_strays(5)]);
    let node = side.node("archive", port, "ARCHIVE");
    side.service.add_auto(&config(&[node])).unwrap();
    settled(&side, &archive, 1, 5);
    let rows = side.studies();
    let other = rows.iter().find(|r| r.patient_id == "P2").unwrap();
    assert_eq!((rows.len(), other.image_count), (2, 2));
    side.library.delete_studies(&[other.id]).unwrap();
    // Its files are as they were, and that is said once more.
    settled(&side, &archive, 2, 5);
    // The archive has corrected them.
    let rows = side.studies();
    let other = rows.iter().find(|r| r.patient_id == "P2").unwrap();
    side.service.pause_auto(true).unwrap();
    side.library.delete_studies(&[other.id]).unwrap();
    archive.held.lock().unwrap()[0] = held(1, 5);
    side.service.pause_auto(false).unwrap();
    wait_for("all of it", || found(&side, 1) == Some(Found::Here));
    archive.rounds(3);
    assert_eq!((archive.sent().len(), side.image_count()), (3, 5));
}

/// Another patient has more images with this UID than the archive has of the study.
#[test]
fn images_of_somebody_else_do_not_stand_for_those_that_did_not_come() {
    let side = Side::new();
    let other = Held {
        name: "Roe^Richard",
        id: "P9",
        born: "19500101",
        ..held(1, 20)
    };
    bring(&side, &other, 11..=20);
    let (archive, port) = Archive::new(&[Held {
        sends: 3,
        ..held(1, 5)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    let id = side.service.add_auto(&config(&[node])).unwrap();
    assert_eq!(given_up(&side, &archive), Reason::CountsDisagree);
    assert_eq!((archive.sent().len(), side.image_count()), (5, 13));
    archive.held.lock().unwrap()[0] = held(1, 5);
    side.service.run_auto_now(id).unwrap();
    wait_for("all of it", || found(&side, 1) == Some(Found::Here));
    archive.rounds(3);
    assert_eq!((archive.sent().len(), side.image_count()), (6, 15));
}

/// What the user has joined is still two studies for a node.
#[test]
fn a_study_that_was_merged_into_another_one_is_counted_alone() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let one = side.import(&write_study(dir.path(), 1, 2));
    let second = tempfile::tempdir().unwrap();
    let other = side.import(&write_study(second.path(), 2, 3));
    side.library.merge_studies(one, &[other]).unwrap();
    let rows = Copies::filed(&side.library, &study_uid(1)).unwrap();
    assert_eq!((rows.len(), rows[0].study, rows[0].images), (1, one, 2));
    let rows = Copies::filed(&side.library, &study_uid(2)).unwrap();
    assert_eq!((rows.len(), rows[0].study, rows[0].images), (1, other, 3));
}

#[test]
fn a_study_that_is_still_made_is_waited_for() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[held(1, 2)]);
    let node = side.node("archive", port, "ARCHIVE");
    let mut slow = config(&[node]);
    slow.every = Duration::from_secs(60);
    let id = side.service.add_auto(&slow).unwrap();
    let round = || {
        let asked = archive.asked();
        side.service.run_auto_now(id).unwrap();
        wait_for("a run", || archive.asked() > asked && !state(&side).running);
    };
    wait_for("the first part", || {
        found(&side, 1) == Some(Found::Here) && !state(&side).running
    });
    archive.held.lock().unwrap()[0] = held(1, 3);
    round();
    assert_eq!(found(&side, 1), Some(Found::Growing));
    archive.held.lock().unwrap()[0] = held(1, 5);
    round();
    assert_eq!(found(&side, 1), Some(Found::Growing));
    assert_eq!(archive.sent().len(), 1);
    round();
    assert_eq!(found(&side, 1), Some(Found::Here));
    assert_eq!((archive.sent().len(), side.image_count()), (2, 5));
}

#[test]
fn a_study_that_never_comes_as_a_whole_is_given_up() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[Held {
        sends: 2,
        ..held(1, 4)
    }]);
    let node = side.node("archive", port, "ARCHIVE");
    let id = side.service.add_auto(&config(&[node])).unwrap();
    let given_up = Found::Failed {
        reason: Reason::CountsDisagree,
        again: None,
    };
    wait_for("the last attempt", || found(&side, 1) == Some(given_up));
    archive.rounds(4);
    assert_eq!(archive.sent().len(), 5);
    // By hand it is tried again.
    side.service.run_auto_now(id).unwrap();
    wait_for("one more attempt", || archive.sent().len() > 5);
    wait_for("the last attempt", || found(&side, 1) == Some(given_up));
    archive.held.lock().unwrap()[0] = held(1, 3);
    wait_for("the rest", || side.image_count() == 3);
}

#[test]
fn a_node_that_fails_is_asked_less_often_and_the_others_go_on() {
    let side = Side::new();
    let (bad, bad_port) = Archive::new(&[held(1, 1)]);
    let (good, good_port) = Archive::new(&[held(2, 1)]);
    bad.refuse.store(true, Ordering::SeqCst);
    let nodes = [
        side.node("bad", bad_port, "BAD"),
        side.node("good", good_port, "GOOD"),
    ];
    let id = side.service.add_auto(&config(&nodes)).unwrap();
    good.rounds(12);
    let bad_state = state(&side).nodes[0];
    assert!(bad_state.failures >= 2, "{bad_state:?}");
    let failed = QueryEnd::Failed(Reason::Answer(0xA700));
    assert_eq!(bad_state.answer, Some((0, failed)));
    // 80, 160, 320 ... against 40 ms.
    assert!(
        bad.asked() * 2 < good.asked(),
        "{} {}",
        bad.asked(),
        good.asked()
    );
    // By hand it is asked at once, and is well again.
    bad.refuse.store(false, Ordering::SeqCst);
    wait_for("a run by hand", || {
        side.service.run_auto_now(id).unwrap();
        found(&side, 1) == Some(Found::Here)
    });
    wait_for("no failures", || state(&side).nodes[0].failures == 0);
}

#[test]
fn runs_never_overlap_and_two_studies_come_at_once() {
    let side = Side::new();
    let all: Vec<Held> = (1..=6).map(|s| held(s, 2)).collect();
    let (archive, port) = Archive::new(&all);
    *archive.delay.lock().unwrap() = Duration::from_millis(60);
    let node = side.node("archive", port, "ARCHIVE");
    let mut first = config(&[node]);
    first.most = 4;
    side.service.add_auto(&first).unwrap();
    for name in ["second", "third"] {
        let other = AutoConfig {
            name: name.into(),
            ..first.clone()
        };
        side.service.add_auto(&other).unwrap();
    }
    wait_for("all studies", || side.image_count() == 12);
    assert!(archive.most_at_once.load(Ordering::SeqCst) <= 2);
    let mut sent = archive.sent();
    sent.sort();
    let wanted: Vec<String> = (1..=6).map(study_uid).collect();
    assert_eq!(sent, wanted, "each study once, for all searches together");
}

#[test]
fn a_change_stops_what_runs() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[held(1, 200)]);
    *archive.delay.lock().unwrap() = Duration::from_millis(50);
    let node = side.node("archive", port, "ARCHIVE");
    let mut fetching = config(&[node]);
    let id = side.service.add_auto(&fetching).unwrap();
    wait_for("the start", || {
        matches!(found(&side, 1), Some(Found::Fetching(_)))
    });
    fetching.retrieve = false;
    side.service.update_auto(id, &fetching).unwrap();
    wait_for("the list", || found(&side, 1) == Some(Found::Listed));
    wait_for("the end", || archive.at_once.load(Ordering::SeqCst) == 0);
    assert!(side.image_count() < 200);
}

#[test]
fn earlier_studies_of_the_same_patient_come_along() {
    let side = Side::new();
    let old = |study, date| Held {
        date,
        ..held(study, 1)
    };
    let (archive, port) = Archive::new(&[held(9, 1)]);
    // The earlier ones are not what the search itself finds.
    let node = side.node("archive", port, "ARCHIVE");
    let mut with = config(&[node]);
    with.most = 1;
    with.every = Duration::from_secs(60);
    with.earlier = Some(Earlier {
        count: 2,
        ..Earlier::default()
    });
    archive.held.lock().unwrap().extend([
        old(1, "20200101"),
        old(2, "20210101"),
        old(3, "20220101"),
        // Not alike, and somebody else with the same ID.
        Held {
            kinds: "MR",
            ..old(4, "20250101")
        },
        Held {
            name: "Roe^Richard",
            ..old(5, "20250101")
        },
    ]);
    side.service.add_auto(&with).unwrap();
    wait_for("three studies", || side.image_count() == 3);
    wait_for("the end", || !state(&side).running);
    assert_eq!(archive.sent(), [study_uid(9), study_uid(3), study_uid(2)]);
    let state = state(&side);
    let of = |s: u32| {
        let mut all = state.found.iter();
        all.find(|f| f.study.study_instance_uid == study_uid(s))
    };
    assert!(of(3).unwrap().earlier || of(3).unwrap().state == Found::Here);
}

#[test]
fn what_makes_no_sense_is_refused() {
    let side = Side::new();
    let node = side.node("a", free_port(), "A");
    let mut quiet = NodeConfig::new("b", "127.0.0.1", free_port(), "B");
    quiet.for_query = false;
    let quiet = side.service.add_node(&quiet).unwrap();
    let refused = |config: &AutoConfig| {
        assert!(side.service.add_auto(config).is_err());
    };
    refused(&config(&[]));
    refused(&config(&[quiet]));
    refused(&config(&[NodeId(77)]));
    let mut off = config(&[node]);
    off.enabled = false;
    let id = side.service.add_auto(&off).unwrap();
    refused(&off);
    assert!(side.service.update_auto(AutoId(id.0 + 1), &off).is_err());
    assert!(side.service.run_auto_now(AutoId(id.0 + 1)).is_err());
    // Its node goes: it says so, and asks nobody.
    side.service.remove_node(node).unwrap();
    side.service.run_auto_now(id).unwrap();
    wait_for("the problem", || state(&side).problem.is_some());
}

#[test]
fn studies_of_a_patient_on_other_nodes() {
    let side = Side::new();
    let (archive, port) = Archive::new(&[
        held(1, 1),
        Held {
            born: "",
            ..held(2, 1)
        },
        Held {
            name: "Roe^Richard",
            ..held(3, 1)
        },
        Held {
            id: "P2",
            ..held(4, 1)
        },
    ]);
    let node = side.node("archive", port, "ARCHIVE");
    let ask = |patient: &PatientKey| {
        let job = side.service.query_patient(&[node], patient, None).unwrap();
        let mut out = Vec::new();
        for event in &job.events {
            if let QueryEvent::Study(_, study) = event {
                let last = study.study_instance_uid.rsplit('.').next().unwrap();
                let number: u32 = last.parse().unwrap();
                out.push((number, patient.matching(&study).is_sure()));
            }
        }
        out.sort();
        out
    };
    let mut jane = PatientKey {
        name: "DOE^JANE".into(),
        id: "P1".into(),
        birth_date: "19700131".into(),
    };
    assert_eq!(ask(&jane), [(1, true), (2, false), (3, false)]);
    let asked = archive.queries.lock().unwrap().remove(0);
    assert_eq!(text(&asked, tags::PATIENT_ID), "P1");
    assert_eq!(text(&asked, tags::PATIENT_NAME), "");
    // Without an ID by name and birth date, and never sure.
    (jane.id, jane.name) = (String::new(), "Doe^Jane".into());
    assert_eq!(ask(&jane), [(1, false), (4, false)]);
    let asked = archive.queries.lock().unwrap().remove(0);
    assert_eq!(text(&asked, tags::PATIENT_BIRTH_DATE), "19700131");
    jane.birth_date.clear();
    assert!(side.service.query_patient(&[node], &jane, None).is_err());
}
