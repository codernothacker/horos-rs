//! Marker values must not show up in the activity log, in errors, in `Debug`
//! output or in tracing output.

use super::peer::*;
use super::*;

const NAME: &str = "Markername^Zoe";
const ID: &str = "MARKERID77";
const UID: &str = "1.2.826.0.1.3680043.10.999.70707";
const FILE: &str = "markerfile";
const AE: &str = "MARKERAE";

fn marked(image: u32) -> InMemDicomObject {
    let mut o = slice(1, 1, image);
    set(&mut o, tags::PATIENT_NAME, VR::PN, NAME);
    set(&mut o, tags::PATIENT_ID, VR::LO, ID);
    set(&mut o, tags::STUDY_INSTANCE_UID, VR::UI, UID);
    set(
        &mut o,
        tags::SERIES_INSTANCE_UID,
        VR::UI,
        &format!("{UID}.1"),
    );
    let uid = format!("{UID}.1.{image}");
    set(&mut o, tags::SOP_INSTANCE_UID, VR::UI, &uid);
    o
}

#[test]
fn nothing_personal_is_written_down() {
    let (side, sink) = (Side::new(), Sink::new());
    side.quick_retries(2);
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let mut shown = String::new();

    // Receive: good, damaged, and a changed duplicate.
    let mut damaged = marked(2);
    damaged.remove_element(tags::ROWS);
    let mut changed = marked(1);
    set(&mut changed, tags::STUDY_DESCRIPTION, VR::LO, "Markertext");
    let paths = [
        write(dir.path(), FILE, &marked(1), EXPLICIT),
        write(dir.path(), &format!("{FILE}2"), &damaged, EXPLICIT),
        write(dir.path(), &format!("{FILE}3"), &changed, EXPLICIT),
    ];
    let events = side.service.events();
    assert_eq!(statuses(&store(port, AE, &paths)), [0, 0xC000, 0]);

    // Query and retrieve, good and bad.
    let archive = serve(|peer| {
        while let Some((field, context, _)) = peer.request() {
            if field == FIND {
                peer.matches(context, &[marked(1)]);
                peer.respond(context, FIND, 0, None, false);
            } else {
                peer.store(&marked(3));
                peer.respond(context, GET, 0xB000, Some([0, 1, 1, 0]), false);
            }
        }
    });
    let archive = side.node("archive", archive, "ARCHIVE");
    let gone = side.node("gone", free_port(), "GONE");
    let search = StudySearch {
        patient_name: NAME.into(),
        patient_id: ID.into(),
        ..Default::default()
    };
    shown += &format!("{search:?}");
    let query = side.service.query(&[archive, gone], &search).unwrap();
    shown += &format!("{query:?}");
    for event in &query.events {
        shown += &format!("{event:?}");
    }
    let request = RetrieveRequest {
        study_instance_uid: UID.into(),
        series_instance_uid: Some(format!("{UID}.1")),
        expected: None,
        patient: None,
    };
    shown += &format!("{request:?}");
    let report = side.service.retrieve(archive, &request).unwrap().wait();
    shown += &format!("{report:?}");
    side.service.retrieve(gone, &request).unwrap().wait();

    // Route and send, good and bad.
    let node = side.node("sink", sink.port, "SINK");
    let mut rule = RuleConfig {
        name: "rule".into(),
        enabled: true,
        node,
        filter: Default::default(),
        trigger: Trigger::Both,
        images_only: false,
        schedule: Schedule::Now,
        earlier: None,
    };
    rule.filter.patient_name = NAME.into();
    side.service.add_rule(&rule).unwrap();
    shown += &format!("{:?}", side.service.rules().unwrap());
    store(port, AE, &paths[..1]);
    wait_for("routing", || sink.count() >= 1);
    let study = side.studies()[0].id;
    let job = side.service.send_study(study, gone, Schedule::Now).unwrap();
    side.finished(job);
    shown += &format!("{:?}", side.service.send_jobs().unwrap());
    shown += &format!("{:?}", side.service.send_job_files(job).unwrap());

    // Searched and retrieved by a node, by somebody else, and to a place that is none.
    side.service
        .add_node(&NodeConfig::new("asker", "127.0.0.1", sink.port, "ASKER"))
        .unwrap();
    let port = side.answer("OURS");
    let query = viewer_net::Query::studies().matching(tags::PATIENT_NAME, NAME);
    let target = viewer_net::RetrieveTarget::Study {
        study_uid: UID.into(),
    };
    let token = CancellationToken::new();
    runtime().block_on(async {
        let found = client(port, "ASKER").find(&query, &token).await.unwrap();
        assert_eq!(found.matches.len(), 1);
        for to in ["ASKER", AE] {
            let moved = client(port, "ASKER")
                .move_to(&target, to, |_| {}, &token)
                .await;
            assert_eq!(moved.unwrap().status == Status::SUCCESS, to == "ASKER");
        }
        assert!(client(port, AE).find(&query, &token).await.is_err());
    });
    let delivered = || side.activity(ActivityKind::Deliver).len() == 2;
    wait_for("the log", delivered);

    // Errors.
    let bad = RetrieveRequest {
        study_instance_uid: NAME.into(),
        ..request
    };
    for e in [
        side.service.retrieve(archive, &bad).unwrap_err(),
        side.service.query_series(archive, NAME, None).unwrap_err(),
        side.service
            .add_node(&NodeConfig::new(NAME, "a b", 1, AE))
            .unwrap_err(),
        side.service.send_job(JobId(12345)).unwrap_err(),
    ] {
        shown += &format!("{e} {e:?}");
    }

    let log = side.service.activity(1000).unwrap();
    for kind in [
        ActivityKind::Receive,
        ActivityKind::Conflict,
        ActivityKind::Query,
        ActivityKind::Retrieve,
        ActivityKind::Route,
        ActivityKind::Send,
        ActivityKind::Answer,
        ActivityKind::Deliver,
    ] {
        assert!(log.iter().any(|a| a.kind == kind), "{kind:?}");
    }
    shown += &format!("{log:?}");
    for reason in log.iter().filter_map(|a| a.reason) {
        shown += &reason.to_string();
    }
    shown += &format!("{:?}", events.try_iter().collect::<Vec<_>>());
    assert!(side.service.shutdown());
    let traced = TRACED.lock().unwrap().clone();
    // The capture works.
    assert!(traced.contains("DICOM SCP is listening"));
    let temp = dir.path().file_name().unwrap().to_str().unwrap();
    let own = side.dir.path().file_name().unwrap().to_str().unwrap();
    for (what, text) in [("output", shown), ("tracing", traced)] {
        let lower = text.to_lowercase();
        for marker in ["marker", "zoe", UID, "1.2.826", temp, own, ".dcm"] {
            let marker = marker.to_lowercase();
            assert!(!lower.contains(&marker), "{marker} is in the {what}");
        }
    }

    // The raw table as well, in case `Activity` leaves something out.
    let db = rusqlite::Connection::open(side.dir.path().join("library").join("pacs.sqlite"));
    let db = db.unwrap();
    let mut query = db.prepare("SELECT * FROM activity").unwrap();
    let columns = query.column_count();
    let mut rows = query.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        for i in 0..columns {
            let value = format!("{:?}", row.get_ref(i).unwrap());
            if let Ok(text) = row.get_ref(i).unwrap().as_str() {
                assert!(
                    ["archive", "gone", "sink", "asker"].contains(&text),
                    "{value}"
                );
            }
        }
    }
}
