//! Answering searches and retrieves, with an archive that does as it is told.

mod common;

use common::*;
use dicom_core::{DataElement, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use viewer_net::*;

#[derive(Default)]
struct Made {
    /// AE titles that are answered.
    known: Vec<&'static str>,
    /// Forgets them when it was asked so often.
    forgets: Option<usize>,
    asked: AtomicUsize,
    /// Matches for every search. `None` searches until it is stopped.
    matches: Option<usize>,
    /// Everything else than the first match comes only after this.
    slow: Duration,
    files: Vec<PathBuf>,
    destination: Mutex<Option<DicomClient>>,
    questions: Mutex<Vec<Question>>,
    events: Mutex<Vec<ServedEvent>>,
    stopped: AtomicBool,
    running: AtomicUsize,
}

impl Archive for Made {
    fn knows(&self, caller: &Caller) -> bool {
        let asked = self.asked.fetch_add(1, Ordering::SeqCst);
        self.forgets.is_none_or(|n| asked < n)
            && self.known.contains(&caller.ae_title.as_str())
            && caller.address.ip().is_loopback()
    }

    fn find(
        &self,
        _: &Caller,
        question: &Question,
        found: &mut dyn FnMut(Match) -> ControlFlow<()>,
        stop: &CancellationToken,
    ) -> Status {
        self.questions.lock().unwrap().push(question.clone());
        self.running.fetch_add(1, Ordering::SeqCst);
        let mut n = 0;
        while self.matches.is_none_or(|all| n < all) {
            n += 1;
            let uid = DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, instance_uid(n as u32));
            let one = Match {
                object: InMemDicomObject::from_element_iter([uid]),
                complete: true,
            };
            if stop.is_cancelled() || found(one).is_break() {
                self.stopped.store(true, Ordering::SeqCst);
                break;
            }
            let until = Instant::now() + self.slow;
            while Instant::now() < until && !stop.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
        Status::SUCCESS
    }

    fn files(&self, _: &Caller, question: &Question) -> Result<Files, Status> {
        self.questions.lock().unwrap().push(question.clone());
        Ok(Files {
            paths: self.files.clone(),
            hold: Box::new(()),
        })
    }

    fn destination(&self, _: &Caller, ae_title: &str) -> Result<DicomClient, Status> {
        let client = self.destination.lock().unwrap().clone();
        let client = client.filter(|_| ae_title == "TARGET");
        client.ok_or(Status::MOVE_DESTINATION_UNKNOWN)
    }

    fn served(&self, _: &Caller, event: ServedEvent) {
        self.events.lock().unwrap().push(event);
    }
}

struct Setup {
    archive: Arc<Made>,
    recorder: Arc<Recorder>,
    server: ScpServer,
    dir: tempfile::TempDir,
}

async fn setup(archive: Made, change: impl FnOnce(&mut ScpConfig)) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(&dir.path().join("in"));
    change(&mut config);
    let (archive, recorder) = (Arc::new(archive), Recorder::new());
    let server = ScpServer::bind_with(config, recorder.clone(), Some(archive.clone()));
    Setup {
        server: server.await.unwrap(),
        archive,
        recorder,
        dir,
    }
}

impl Setup {
    /// `client` calls itself TEST-SCU.
    fn client(&self) -> DicomClient {
        client(self.server.local_addr())
    }

    async fn last(&self) -> ServedEvent {
        wait_until("the end is told", || {
            !self.archive.events.lock().unwrap().is_empty()
        })
        .await;
        self.archive.events.lock().unwrap().pop().unwrap()
    }
}

fn known() -> Vec<&'static str> {
    vec!["TEST-SCU"]
}

fn study() -> RetrieveTarget {
    RetrieveTarget::Study {
        study_uid: "1.2.3".into(),
    }
}

/// Three files, one of them compressed.
fn three(dir: &std::path::Path) -> Vec<PathBuf> {
    vec![
        write_file(dir, CT, 1, ELE, 64),
        write_file(dir, CT, 2, ILE, 64),
        write_file(dir, SC, 3, JPEG, 64),
    ]
}

#[tokio::test]
async fn strangers_get_no_answer() {
    // It receives too: a stranger may send, but not ask.
    let t = setup(
        Made {
            known: vec!["SOMEBODY"],
            matches: Some(3),
            ..Made::default()
        },
        |_| {},
    )
    .await;
    let client = t.client();
    assert_eq!(client.echo(&token()).await.unwrap(), Status::SUCCESS);
    let refused = client.find(&Query::studies(), &token()).await;
    assert!(
        matches!(refused, Err(Error::NoAcceptedContext)),
        "{refused:?}"
    );
    let refused = client.move_to(&study(), "TARGET", |_| {}, &token()).await;
    assert!(
        matches!(refused, Err(Error::NoAcceptedContext)),
        "{refused:?}"
    );
    let storage = StorageConfig::new(t.dir.path().join("got"));
    let get = client
        .get(
            &study(),
            &GetOptions::default(),
            storage,
            Recorder::new(),
            |_| {},
            &token(),
        )
        .await;
    assert!(matches!(get, Err(Error::NoAcceptedContext)), "{get:?}");
    // It receives nothing: a stranger does not even get in.
    let t = setup(
        Made {
            known: vec!["SOMEBODY"],
            ..Made::default()
        },
        |c| c.receives = false,
    )
    .await;
    let refused = t.client().echo(&token()).await;
    let expected = Rejection::CallingAeNotRecognized;
    assert!(
        matches!(refused, Err(Error::Rejected(r)) if r == expected),
        "{refused:?}"
    );
    assert!(t.archive.questions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn who_is_no_longer_known_gets_no_answer_on_an_old_connection() {
    let t = setup(
        Made {
            known: known(),
            matches: Some(3),
            forgets: Some(1),
            ..Made::default()
        },
        |_| {},
    )
    .await;
    let found = t.client().find(&Query::studies(), &token()).await.unwrap();
    assert_eq!(
        (found.matches.len(), found.status),
        (0, Status::NOT_AUTHORIZED)
    );
    assert!(t.archive.questions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn who_may_ask_may_not_send_by_that() {
    let t = setup(
        Made {
            known: known(),
            matches: Some(1),
            ..Made::default()
        },
        |c| c.receives = false,
    )
    .await;
    assert_eq!(t.client().echo(&token()).await.unwrap(), Status::SUCCESS);
    let file = write_file(t.dir.path(), CT, 1, ELE, 8);
    let report = t
        .client()
        .store(std::slice::from_ref(&file), None, |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(report.items[0].outcome, StoreOutcome::NotAccepted);
    // Nor when others may send.
    let change = |c: &mut ScpConfig| c.allowed_calling_aes = Some(vec!["FRIEND".into()]);
    let t = setup(
        Made {
            known: known(),
            matches: Some(1),
            ..Made::default()
        },
        change,
    )
    .await;
    let report = t
        .client()
        .store(std::slice::from_ref(&file), None, |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(report.items[0].outcome, StoreOutcome::NotAccepted);
    assert_eq!(t.recorder.count(), 0);
    let found = t.client().find(&Query::studies(), &token()).await.unwrap();
    assert_eq!((found.matches.len(), found.status), (1, Status::SUCCESS));
}

#[tokio::test]
async fn a_search_is_answered_up_to_the_limit() {
    let t = setup(
        Made {
            known: known(),
            matches: Some(7),
            ..Made::default()
        },
        |c| c.serve.results = 7,
    )
    .await;
    let query = Query::studies().matching(tags::PATIENT_NAME, "MÜLLER*");
    let found = t.client().find(&query, &token()).await.unwrap();
    assert_eq!((found.matches.len(), found.status), (7, Status::SUCCESS));
    let question = t.archive.questions.lock().unwrap()[0].clone();
    assert_eq!((question.root, question.level), (Root::Study, Level::Study));
    assert_eq!(question.value(tags::PATIENT_NAME), "MÜLLER*");
    assert_eq!(question.character_set, "ISO_IR 192");
    assert!(!format!("{question:?}").contains("MÜLLER"));
    let event = t.last().await;
    assert_eq!(
        (event.what, event.status, event.done),
        (Served::Find, Some(Status::SUCCESS), 7)
    );

    let t = setup(
        Made {
            known: known(),
            matches: None,
            ..Made::default()
        },
        |c| c.serve.results = 7,
    )
    .await;
    let found = t.client().find(&Query::studies(), &token()).await.unwrap();
    // Not a success, or a part would look like everything.
    assert_eq!(
        (found.matches.len(), found.status),
        (7, Status::OUT_OF_RESOURCES)
    );
    wait_until("the search has ended", || {
        t.archive.stopped.load(Ordering::SeqCst)
    })
    .await;
}

#[tokio::test]
async fn a_search_ends_when_it_is_cancelled_or_takes_too_long() {
    let slow = || Made {
        known: known(),
        slow: Duration::from_secs(60),
        ..Made::default()
    };
    let t = setup(slow(), |_| {}).await;
    let cancel = token();
    let status = t
        .client()
        .find_each(&Query::studies(), |_| ControlFlow::Break(()), &cancel)
        .await;
    assert_eq!(status.unwrap(), Status::CANCEL);
    wait_until("the search has ended", || {
        t.archive.running.load(Ordering::SeqCst) == 0
    })
    .await;
    assert_eq!(t.last().await.status, Some(Status::CANCEL));

    let t = setup(slow(), |c| c.serve.find_time = Duration::from_millis(300)).await;
    let found = t.client().find(&Query::studies(), &token()).await.unwrap();
    assert_eq!(
        (found.matches.len(), found.status),
        (1, Status::OUT_OF_RESOURCES)
    );
    wait_until("the search has ended", || {
        t.archive.running.load(Ordering::SeqCst) == 0
    })
    .await;

    // The peer is gone without a word.
    let t = setup(slow(), |_| {}).await;
    let (client, query) = (t.client(), Query::studies());
    let asking = tokio::spawn(async move { client.find(&query, &token()).await.map(|_| ()) });
    wait_until("the search runs", || {
        t.archive.running.load(Ordering::SeqCst) == 1
    })
    .await;
    asking.abort();
    wait_until("the search has ended", || {
        t.archive.running.load(Ordering::SeqCst) == 0
    })
    .await;
    assert_eq!(t.last().await.status, None);

    // The server stops.
    let t = setup(slow(), |_| {}).await;
    let (client, query) = (t.client(), Query::studies());
    let asking = tokio::spawn(async move { client.find(&query, &token()).await.map(|_| ()) });
    wait_until("the search runs", || {
        t.archive.running.load(Ordering::SeqCst) == 1
    })
    .await;
    let start = Instant::now();
    t.server.shutdown().await;
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(asking.await.unwrap().is_err());
}

#[tokio::test]
async fn too_many_at_once_are_refused() {
    let made = Made {
        known: known(),
        slow: Duration::from_secs(60),
        ..Made::default()
    };
    let t = setup(made, |c| c.serve.finds = 1).await;
    let (client, query, cancel) = (t.client(), Query::studies(), token());
    let stop = cancel.clone();
    let first = tokio::spawn(async move { client.find(&query, &stop).await });
    wait_until("the search runs", || {
        t.archive.running.load(Ordering::SeqCst) == 1
    })
    .await;
    let second = t.client().find(&Query::studies(), &token()).await.unwrap();
    assert_eq!(
        (second.matches.len(), second.status),
        (0, Status::OUT_OF_RESOURCES)
    );
    cancel.cancel();
    assert_eq!(first.await.unwrap().unwrap().status, Status::CANCEL);
    // There is room again.
    let cancel = token();
    let (client, query) = (t.client(), Query::studies());
    let third = client.find_each(&query, |_| ControlFlow::Break(()), &cancel);
    assert_eq!(third.await.unwrap(), Status::CANCEL);
}

#[test]
fn questions_that_make_no_sense_are_refused() {
    let read = |root, retrieve, keys: &[(dicom_core::Tag, VR, &str)]| {
        let elements = keys
            .iter()
            .map(|(tag, vr, v)| DataElement::new(*tag, *vr, *v));
        Question::read(
            root,
            &InMemDicomObject::from_element_iter(elements),
            retrieve,
        )
    };
    let level = |l| (tags::QUERY_RETRIEVE_LEVEL, VR::CS, l);
    let study = |u| (tags::STUDY_INSTANCE_UID, VR::UI, u);
    let series = |u| (tags::SERIES_INSTANCE_UID, VR::UI, u);
    let image = |u| (tags::SOP_INSTANCE_UID, VR::UI, u);
    let patient = |i| (tags::PATIENT_ID, VR::LO, i);
    let (s, p) = (Root::Study, Root::Patient);
    let good: &[(Root, bool, &[_])] = &[
        (s, false, &[level("STUDY")]),
        (s, false, &[level("STUDY"), study("*")]),
        (s, false, &[level("STUDY"), study("1.2\\1.3")]),
        (s, false, &[level("SERIES"), study("1.2")]),
        (s, false, &[level("IMAGE"), study("1.2"), series("1.3")]),
        (s, true, &[level("STUDY"), study("1.2\\1.3")]),
        (
            s,
            true,
            &[
                level("IMAGE"),
                study("1.2"),
                series("1.3"),
                image("1.4\\1.5"),
            ],
        ),
        (p, false, &[level("PATIENT"), patient("A*")]),
        (p, true, &[level("PATIENT"), patient("A1")]),
        (p, false, &[level("STUDY"), patient("A1")]),
        (p, true, &[level("STUDY"), patient("A1"), study("1.2")]),
    ];
    for (root, retrieve, keys) in good {
        assert!(
            read(*root, *retrieve, keys).is_ok(),
            "{root:?} {retrieve} {keys:?}"
        );
    }
    let bad: &[(Root, bool, &[_])] = &[
        (s, false, &[]),
        (s, false, &[level("PATIENT")]),
        (s, false, &[level("EVERYTHING")]),
        (s, false, &[level("STUDY"), study("1..2")]),
        (s, false, &[level("SERIES")]),
        (s, false, &[level("SERIES"), study("*")]),
        (s, false, &[level("SERIES"), study("1.2\\1.3")]),
        (s, false, &[level("IMAGE"), study("1.2")]),
        // Would be everything.
        (s, true, &[level("STUDY")]),
        (s, true, &[level("STUDY"), study("*")]),
        (s, true, &[level("IMAGE"), study("1.2"), series("1.3")]),
        (p, true, &[level("PATIENT")]),
        (p, true, &[level("PATIENT"), patient("*")]),
        (p, true, &[level("PATIENT"), patient("A\\B")]),
        (p, false, &[level("STUDY")]),
        (p, false, &[level("STUDY"), patient("A*")]),
        (p, true, &[level("STUDY"), study("1.2")]),
    ];
    for (root, retrieve, keys) in bad {
        let read = read(*root, *retrieve, keys);
        assert_eq!(
            read,
            Err(Status::DATASET_MISMATCH),
            "{root:?} {retrieve} {keys:?}"
        );
    }
    let mut many = InMemDicomObject::from_element_iter(
        (0..300).map(|n| DataElement::new(dicom_core::Tag(0x0009, 0x1000 + n), VR::LO, "x")),
    );
    many.put(DataElement::new(
        tags::QUERY_RETRIEVE_LEVEL,
        VR::CS,
        "STUDY",
    ));
    let read = Question::read(Root::Study, &many, false);
    assert_eq!(read, Err(Status::CANNOT_UNDERSTAND));
}

#[tokio::test]
async fn get_sends_over_the_connection_of_the_peer() {
    let source = tempfile::tempdir().unwrap();
    let mut files = three(source.path());
    files.push(source.path().join("gone"));
    let made = Made {
        known: known(),
        files: files.clone(),
        ..Made::default()
    };
    // It takes nothing, but sends.
    let t = setup(made, |c| c.receives = false).await;
    let got = Recorder::new();
    // Of several in one context only one can be agreed on, without knowing the files.
    let options = GetOptions {
        compressed: vec![JPEG.into()],
        ..GetOptions::default()
    };
    let mut progress = Vec::new();
    let outcome = t
        .client()
        .get(
            &study(),
            &options,
            StorageConfig::new(t.dir.path().join("got")),
            got.clone(),
            |p| progress.push((p.remaining, p.completed, p.failed)),
            &token(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::WARNING);
    let s = outcome.sub_operations;
    assert_eq!(
        (s.completed, s.failed, s.warning),
        (Some(3), Some(1), Some(0))
    );
    assert_eq!(s.remaining, None);
    assert_eq!(progress[0], (Some(3), Some(1), Some(0)));
    assert_eq!(progress[2], (Some(1), Some(3), Some(0)));
    for n in 1..=3 {
        assert_same(&open(&got.path_of(n)), &open(&files[n as usize - 1]));
    }
    let event = t.last().await;
    assert_eq!((event.what, event.done, event.failed), (Served::Get, 3, 1));
}

#[tokio::test]
async fn get_can_be_cancelled() {
    let source = tempfile::tempdir().unwrap();
    let files = (1..=60)
        .map(|n| write_file(source.path(), CT, n, ELE, 256))
        .collect();
    let t = setup(
        Made {
            known: known(),
            files,
            ..Made::default()
        },
        |_| {},
    )
    .await;
    let (cancel, got) = (token(), Recorder::new());
    let stop = cancel.clone();
    let outcome = t
        .client()
        .get(
            &study(),
            &GetOptions::default(),
            StorageConfig::new(t.dir.path().join("got")),
            got.clone(),
            move |p| {
                if p.completed >= Some(5) {
                    stop.cancel();
                }
            },
            &cancel,
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::CANCEL);
    let s = outcome.sub_operations;
    assert!((5..60).contains(&s.completed.unwrap()), "{s:?}");
    assert_eq!(s.completed.unwrap() + s.remaining.unwrap(), 60);
    assert_eq!(got.count(), usize::from(s.completed.unwrap()));
}

/// A node that takes what is moved to it.
async fn target(t: &Setup, handler: Arc<Recorder>, dir: &std::path::Path) -> ScpServer {
    let server = ScpServer::bind(scp_config(dir), handler).await.unwrap();
    *t.archive.destination.lock().unwrap() = Some(client(server.local_addr()));
    server
}

#[tokio::test]
async fn move_sends_to_the_node_of_that_name_only() {
    let source = tempfile::tempdir().unwrap();
    let files = three(source.path());
    let t = setup(
        Made {
            known: known(),
            files: files.clone(),
            ..Made::default()
        },
        |_| {},
    )
    .await;
    let (got, dir) = (Recorder::new(), tempfile::tempdir().unwrap());
    let server = target(&t, got.clone(), dir.path()).await;
    let outcome = t
        .client()
        .move_to(&study(), "ELSEWHERE", |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::MOVE_DESTINATION_UNKNOWN);
    // Nothing was even looked for.
    assert!(t.archive.questions.lock().unwrap().is_empty());
    assert_eq!(got.count(), 0);
    let _ = t.last().await;

    let mut remaining = Vec::new();
    let progress = |p: SubOperations| remaining.extend(p.remaining);
    let outcome = t
        .client()
        .move_to(&study(), "TARGET", progress, &token())
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::SUCCESS, "{outcome:?}");
    assert_eq!(outcome.sub_operations.completed, Some(3));
    assert!(remaining.ends_with(&[2, 1, 0]), "{remaining:?}");
    for n in 1..=3 {
        assert_same(&open(&got.path_of(n)), &open(&files[n as usize - 1]));
    }

    // The target has gone.
    server.shutdown().await;
    let outcome = t
        .client()
        .move_to(&study(), "TARGET", |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::CANNOT_PERFORM_SUBOPERATIONS);
    assert_eq!(outcome.sub_operations.failed, Some(3));
    let uids: Vec<_> = (1..=3).map(instance_uid).collect();
    assert_eq!(outcome.failed_instances, uids);
}

#[tokio::test]
async fn move_ends_with_a_cancel_or_with_the_one_who_asked() {
    let source = tempfile::tempdir().unwrap();
    let files: Vec<_> = (1..=300)
        .map(|n| write_file(source.path(), CT, n, ELE, 128))
        .collect();
    let made = || Made {
        known: known(),
        files: files.clone(),
        ..Made::default()
    };
    let t = setup(made(), |_| {}).await;
    let (got, dir) = (Recorder::new(), tempfile::tempdir().unwrap());
    let _server = target(&t, got.clone(), dir.path()).await;
    let cancel = token();
    let stop = cancel.clone();
    let progress = move |p: SubOperations| {
        if p.completed >= Some(2) {
            stop.cancel();
        }
    };
    let outcome = t
        .client()
        .move_to(&study(), "TARGET", progress, &cancel)
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::CANCEL);
    let s = outcome.sub_operations;
    assert!(s.completed.unwrap() < 300, "{s:?}");
    assert_eq!(s.completed.unwrap() + s.remaining.unwrap(), 300, "{s:?}");

    let t = setup(made(), |_| {}).await;
    let (got, dir) = (Recorder::new(), tempfile::tempdir().unwrap());
    let _server = target(&t, got.clone(), dir.path()).await;
    let client = t.client();
    let asking = tokio::spawn(async move {
        client
            .move_to(&study(), "TARGET", |_| {}, &token())
            .await
            .map(|_| ())
    });
    wait_until("the first object", || got.count() > 0).await;
    asking.abort();
    let event = t.last().await;
    assert_eq!(event.status, None);
    let count = got.count();
    assert!(count < 300);
}
