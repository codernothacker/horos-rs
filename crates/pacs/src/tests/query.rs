use super::peer::*;
use super::*;

fn row(study: u32, name: &str, modalities: &str, images: u32) -> InMemDicomObject {
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
        DataElement::new(tags::STUDY_DATE, VR::DA, "20240115"),
        DataElement::new(tags::ACCESSION_NUMBER, VR::SH, "ACC1"),
        DataElement::new(tags::MODALITIES_IN_STUDY, VR::CS, modalities),
        DataElement::new(tags::PATIENT_NAME, VR::PN, name),
        DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, study_uid(study)),
        DataElement::new(
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
            VR::IS,
            images.to_string(),
        ),
    ])
}

fn text(object: &InMemDicomObject, tag: Tag) -> String {
    crate::values::text(object, tag)
}

/// Node, results, unusable results, and how it ended.
type Finished = (NodeId, u32, u32, QueryEnd);

fn collect(job: &QueryJob) -> (Vec<(NodeId, StudyResult)>, Vec<Finished>) {
    let (mut rows, mut ends) = (Vec::new(), Vec::new());
    for event in &job.events {
        match event {
            QueryEvent::Study(node, row) => rows.push((node, *row)),
            QueryEvent::NodeDone {
                node,
                rows,
                unusable,
                end,
                ..
            } => ends.push((node, rows, unusable, end)),
            QueryEvent::Series(..) => panic!("no series was asked for"),
        }
    }
    (rows, ends)
}

#[test]
fn several_nodes_at_once() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    // Two of the two images of study 1, one of the three of study 2.
    let of_anna = |study, n| {
        let one = |i| {
            let mut object = slice(study, 1, i);
            set(
                &mut object,
                tags::SPECIFIC_CHARACTER_SET,
                VR::CS,
                "ISO_IR 192",
            );
            set(&mut object, tags::PATIENT_NAME, VR::PN, "Müller^Anna");
            write(dir.path(), &format!("{study}-{i}"), &object, EXPLICIT)
        };
        (1..=n).map(one).collect::<Vec<_>>()
    };
    side.import(&of_anna(1, 2));
    side.import(&of_anna(2, 1));

    let good = serve(|peer| {
        let (field, context, id) = peer.request().unwrap();
        assert_eq!(field, FIND);
        assert_eq!(text(&id, tags::QUERY_RETRIEVE_LEVEL), "STUDY");
        assert_eq!(text(&id, tags::PATIENT_NAME), "müller*anna*");
        assert_eq!(text(&id, tags::PATIENT_ID), "7");
        assert_eq!(text(&id, tags::STUDY_DESCRIPTION), "*knee*left*");
        assert_eq!(text(&id, tags::STUDY_DATE), "20240101-");
        assert_eq!(text(&id, tags::ACCESSION_NUMBER), "A?1");
        // Two modalities cannot be asked for.
        assert_eq!(text(&id, tags::MODALITIES_IN_STUDY), "");
        let mut no_uid = row(9, "X", "CT", 1);
        set(&mut no_uid, tags::STUDY_INSTANCE_UID, VR::UI, "not a uid");
        let rows = [
            row(1, "Müller^Anna", "CT\\SR", 2),
            row(2, "Müller^Anna", "MR", 3),
            row(3, "Müller^Anna", "US", 3),
            no_uid,
            row(4, "Müller^Anna", "CT", 3),
        ];
        peer.matches(context, &rows);
        peer.respond(context, FIND, 0, None, false);
        peer.end();
    });
    let refuses = serve(|peer| {
        let (_, context, _) = peer.request().unwrap();
        peer.matches(context, &[row(5, "Müller^Anna", "CT", 1)]);
        peer.respond(context, FIND, 0xC001, None, false);
        peer.end();
    });
    let nodes = [
        side.node("good", good, "GOOD"),
        side.node("dead", free_port(), "DEAD"),
        side.node("refuses", refuses, "REFUSES"),
    ];
    let search = StudySearch {
        patient_name: " müller  anna ".into(),
        patient_id: "7".into(),
        accession_number: "A\\1".into(),
        description: "knee left".into(),
        date_from: Some("20240101".into()),
        modalities: vec!["ct".into(), "MR".into()],
        ..Default::default()
    };
    let (rows, mut ends) = collect(&side.service.query(&nodes, &search).unwrap());
    ends.sort_by_key(|e| e.0);
    assert_eq!(
        ends,
        [
            (nodes[0], 3, 1, QueryEnd::Complete),
            (nodes[1], 0, 0, QueryEnd::Failed(Reason::CannotConnect)),
            (nodes[2], 1, 0, QueryEnd::Failed(Reason::Answer(0xC001))),
        ]
    );
    let of_good: Vec<_> = rows.iter().filter(|r| r.0 == nodes[0]).collect();
    let first = &of_good[0].1;
    assert_eq!(first.patient_name, "Müller^Anna");
    assert_eq!(first.modalities, ["CT", "SR"]);
    assert_eq!(first.image_count, Some(2));
    let complete: Vec<_> = of_good
        .iter()
        .map(|r| r.1.local.map(|l| (l.images, l.complete)))
        .collect();
    assert_eq!(
        complete,
        [Some((2, Some(true))), Some((1, Some(false))), None]
    );
    assert_eq!(side.activity(ActivityKind::Query).len(), 3);
}

#[test]
fn limit_and_cancel() {
    // Sends rows until it is told to stop.
    let port = serve(|peer| {
        let (_, context, _) = peer.request().unwrap();
        peer.matches(
            context,
            &(1..=20).map(|n| row(n, "A", "CT", 1)).collect::<Vec<_>>(),
        );
        let (field, ..) = peer.request().unwrap();
        assert_eq!(field, CANCEL);
        peer.respond(context, FIND, 0xFE00, None, false);
        peer.end();
    });
    let side = Side::new();
    let node = side.node("node", port, "NODE");
    let limited = StudySearch {
        limit: Some(5),
        ..Default::default()
    };
    let (rows, ends) = collect(&side.service.query(&[node], &limited).unwrap());
    assert_eq!(rows.len(), 5);
    assert_eq!(ends, [(node, 5, 0, QueryEnd::LimitReached)]);

    let job = side
        .service
        .query(&[node], &StudySearch::default())
        .unwrap();
    for _ in 0..20 {
        assert!(matches!(job.events.recv(), Ok(QueryEvent::Study(..))));
    }
    job.cancel();
    let (rows, ends) = collect(&job);
    assert_eq!(rows.len(), 0);
    assert_eq!(ends, [(node, 20, 0, QueryEnd::Cancelled)]);
}

/// Answers with these rows, and ends with this status.
fn answers(rows: Vec<InMemDicomObject>, status: u16) -> (Vec<StudyResult>, Finished) {
    let port = serve(move |peer| {
        let (_, context, _) = peer.request().unwrap();
        peer.matches(context, &rows);
        peer.respond(context, FIND, status, None, false);
        peer.end();
    });
    let side = Side::new();
    let node = side.node("node", port, "NODE");
    let search = StudySearch {
        modalities: vec!["CT".into()],
        ..Default::default()
    };
    let (rows, ends) = collect(&side.service.query(&[node], &search).unwrap());
    (rows.into_iter().map(|r| r.1).collect(), ends[0])
}

#[test]
fn a_node_cannot_go_on_with_answers_that_nobody_sees() {
    let other = |n| row(n, "A", "MR", 1);
    let (rows, end) = answers((0..400).map(other).collect(), 0);
    assert!(rows.is_empty());
    assert_eq!((end.1, end.2, end.3), (0, 0, QueryEnd::LimitReached));
    let no_uid = |_| {
        let mut row = row(1, "A", "CT", 1);
        set(&mut row, tags::STUDY_INSTANCE_UID, VR::UI, "x");
        row
    };
    let (_, end) = answers((0..400).map(no_uid).collect(), 0);
    assert_eq!((end.1, end.2, end.3), (0, 300, QueryEnd::LimitReached));
}

#[test]
fn long_texts_are_cut_but_never_those_of_the_patient() {
    let mut long = row(1, "Doe^Jane", "CT", 1);
    set(
        &mut long,
        tags::STUDY_DESCRIPTION,
        VR::UT,
        &"é".repeat(3000),
    );
    let kinds = vec!["CT"; 1000].join("\\");
    set(&mut long, tags::MODALITIES_IN_STUDY, VR::CS, &kinds);
    let mut who = row(2, "Doe^Jane", "CT", 1);
    set(&mut who, tags::PATIENT_ID, VR::UT, &"9".repeat(1000));
    let (rows, end) = answers(vec![long, who], 0);
    assert_eq!((rows.len(), end.2), (1, 1));
    assert_eq!(rows[0].description.chars().count(), 257);
    assert_eq!(rows[0].modalities.len(), 32);
}

#[test]
fn a_node_that_stops_a_query_has_not_answered_it() {
    let (rows, end) = answers(vec![row(1, "A", "CT", 1)], 0xFE00);
    assert_eq!(rows.len(), 1);
    assert_eq!(end.3, QueryEnd::Failed(Reason::Answer(0xFE00)));
}

#[test]
fn series_of_a_study() {
    let port = serve(|peer| {
        let (_, context, id) = peer.request().unwrap();
        assert_eq!(text(&id, tags::QUERY_RETRIEVE_LEVEL), "SERIES");
        assert_eq!(text(&id, tags::STUDY_INSTANCE_UID), study_uid(1));
        let rows = [1, 2].map(|n| {
            InMemDicomObject::from_element_iter([
                DataElement::new(tags::MODALITY, VR::CS, "CT"),
                DataElement::new(tags::SERIES_INSTANCE_UID, VR::UI, series_uid(1, n)),
                DataElement::new(tags::SERIES_NUMBER, VR::IS, n.to_string()),
                DataElement::new(tags::NUMBER_OF_SERIES_RELATED_INSTANCES, VR::IS, "3"),
            ])
        });
        peer.matches(context, &rows);
        peer.respond(context, FIND, 0, None, false);
        peer.end();
    });
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let study = side.import(&write_study(dir.path(), 1, 3));
    let node = side.node("node", port, "NODE");
    let who = |name: &str| PatientKey {
        name: name.into(),
        id: "ID1".into(),
        birth_date: String::new(),
    };
    let first = who("Test^Patient1");
    let job = side
        .service
        .query_series(node, &study_uid(1), Some(&first))
        .unwrap();
    let rows: Vec<_> = job
        .events
        .iter()
        .filter_map(|e| match e {
            QueryEvent::Series(_, row) => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].series_number, Some(1));
    let here = LocalCopy {
        study,
        images: 3,
        complete: Some(true),
        differs: false,
        unknown: false,
    };
    assert_eq!((rows[0].local, rows[1].local), (Some(here), None));
    assert!(side.service.query_series(node, "", None).is_err());
}

fn wanted(expected: Option<u32>) -> RetrieveRequest {
    RetrieveRequest {
        study_instance_uid: study_uid(1),
        series_instance_uid: None,
        expected,
        patient: None,
    }
}

/// C-GET from a node that sends `sends` slices and then tells `counts`.
fn get(
    sends: u16,
    counts: Option<[u16; 4]>,
    status: u16,
    expected: Option<u32>,
) -> (Side, RetrieveReport) {
    let port = serve(move |peer| {
        let (field, context, _) = peer.request().unwrap();
        assert_eq!(field, GET);
        for n in 1..=sends {
            assert_eq!(peer.store(&slice(1, 1, n.into())), Some(0));
            if counts.is_some() {
                peer.respond(context, GET, 0xFF00, Some([sends - n, n, 0, 0]), false);
            }
        }
        peer.respond(context, GET, status, counts, false);
        peer.end();
    });
    let side = Side::new();
    let node = side.node("node", port, "NODE");
    let job = side.service.retrieve(node, &wanted(expected)).unwrap();
    let report = job.wait().unwrap();
    (side, report)
}

#[test]
fn get_is_complete_only_when_the_numbers_agree() {
    use RetrieveEnd::*;
    let (side, report) = get(3, Some([0, 3, 0, 0]), 0, Some(3));
    assert_eq!(report.end, Complete);
    assert_eq!(report.counts.requested, Some(3));
    assert_eq!(side.image_count(), 3);
    let log = side.activity(ActivityKind::Retrieve);
    assert_eq!(log[0].result, ActivityResult::Success);
    assert_eq!(log[0].counts.ok, 3);

    let cases = [
        // The node says 4 and sends 3.
        (3, Some([0, 4, 0, 0]), 0, None, Reason::CountsDisagree),
        // One could not be sent.
        (3, Some([0, 3, 1, 0]), 0xB000, None, Reason::CountsDisagree),
        // The query promised more.
        (3, Some([0, 3, 0, 0]), 0, Some(5), Reason::CountsDisagree),
        (3, None, 0, None, Reason::CountsUnknown),
        (0, Some([0, 0, 0, 0]), 0, None, Reason::NothingFound),
        (2, Some([0, 2, 0, 0]), 0xA702, None, Reason::Answer(0xA702)),
    ];
    for (sends, counts, status, expected, reason) in cases {
        let (side, report) = get(sends, counts, status, expected);
        assert_eq!(report.end, Incomplete(reason));
        assert_eq!(report.counts.received, u32::from(sends));
        let log = side.activity(ActivityKind::Retrieve);
        assert_ne!(log[0].result, ActivityResult::Success);
    }
    // The node tells nothing, but the query did.
    assert_eq!(get(3, None, 0, Some(3)).1.end, Complete);
    assert_eq!(
        get(0, None, 0xA900, None).1.end,
        Failed(Reason::Answer(0xA900))
    );
}

#[test]
fn get_is_cancelled_in_the_middle() {
    let port = serve(|peer| {
        let (_, context, _) = peer.request().unwrap();
        for n in 1.. {
            if peer.store(&slice(1, 1, n)).is_none() {
                break;
            }
            let done = n as u16;
            peer.respond(context, GET, 0xFF00, Some([1000 - done, done, 0, 0]), false);
            std::thread::sleep(Duration::from_millis(20));
        }
        // The answer to the last object, after the cancel request.
        peer.receive();
        peer.respond(context, GET, 0xFE00, None, false);
        peer.end();
    });
    let side = Side::new();
    let node = side.node("node", port, "NODE");
    let job = side.service.retrieve(node, &wanted(None)).unwrap();
    wait_for("some objects", || side.image_count() >= 3);
    job.cancel();
    let report = job.wait().unwrap();
    assert_eq!(report.end, RetrieveEnd::Cancelled);
    // What was answered is there.
    assert_eq!(side.image_count(), report.counts.received);
    assert_eq!(files(&side.library.incoming_dir()).len(), 0);
}

fn move_node(side: &Side, port: u16) -> NodeId {
    let mut config = NodeConfig::new("mover", "127.0.0.1", port, "MOVER");
    config.retrieve = RetrieveMethod::Move;
    side.service.add_node(&config).unwrap()
}

#[test]
fn move_needs_the_listener() {
    let side = Side::new();
    let node = move_node(&side, 1);
    let refused = side.service.retrieve(node, &wanted(None));
    assert!(matches!(refused, Err(Error::ListenerOff)));
}

#[test]
fn move_counts_what_arrives_at_the_listener() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let listener = side.listen("OURS");
    let paths = write_study(dir.path(), 1, 3);
    let other = write_study(dir.path(), 2, 1);
    let port = serve(move |peer| {
        let (field, context, id) = peer.request().unwrap();
        assert_eq!(field, MOVE);
        assert_eq!(text(&id, tags::STUDY_INSTANCE_UID), study_uid(1));
        peer.respond(context, MOVE, 0xFF00, Some([3, 0, 0, 0]), false);
        // Something else at the same time, and the last object late.
        store(listener, "ELSEWHERE", &other);
        store(listener, "MOVER_OUT", &paths[..2]);
        peer.respond(context, MOVE, 0, Some([0, 3, 0, 0]), false);
        std::thread::sleep(Duration::from_millis(300));
        store(listener, "MOVER_OUT", &paths[2..]);
        peer.end();
    });
    let node = move_node(&side, port);
    let report = side.service.retrieve(node, &wanted(None)).unwrap();
    let report = report.wait().unwrap();
    assert_eq!(report.end, RetrieveEnd::Complete, "{report:?}");
    assert_eq!(report.counts.received, 3);
    assert_eq!(side.image_count(), 4);
}
