//! Answering the searches and retrieves of nodes.

use std::io::{Read, Write};
use std::ops::ControlFlow;
use std::process::{Command, Stdio};

use viewer_net::{
    Archive, Caller, GetOptions, Match, Query, Question, RetrieveOutcome, RetrieveTarget, Root,
};

use super::*;
use crate::answer::Answers;

/// Two studies of one patient, one of somebody else.
fn filled() -> Side {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let mut paths = write_study(dir.path(), 1, 3);
    let mut add = |name: &str, change: &dyn Fn(&mut InMemDicomObject), mut object| {
        change(&mut object);
        paths.push(write(dir.path(), name, &object, EXPLICIT));
    };
    add("sr", &|_| {}, report(1, 2, 1));
    add(
        "later",
        &|o| {
            set(o, tags::PATIENT_NAME, VR::PN, "Test^Patient1");
            set(o, tags::PATIENT_ID, VR::LO, "ID1");
            set(o, tags::STUDY_DATE, VR::DA, "20250301");
            set(o, tags::STUDY_TIME, VR::TM, "101530");
            set(o, tags::MODALITY, VR::CS, "MR");
            set(o, tags::STUDY_DESCRIPTION, VR::LO, "Knee left");
        },
        slice(2, 1, 1),
    );
    add(
        "other",
        &|o| {
            set(o, tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192");
            set(o, tags::PATIENT_NAME, VR::PN, "Müller^Jörg");
            set(o, tags::PATIENT_BIRTH_DATE, VR::DA, "19700102");
            set(o, tags::ACCESSION_NUMBER, VR::SH, "A-3/7");
            set(o, tags::REFERRING_PHYSICIAN_NAME, VR::PN, "Ward^Two");
            set(o, tags::INSTITUTION_NAME, VR::LO, "Clinic");
        },
        slice(3, 1, 1),
    );
    side.import(&paths);
    side
}

fn text(object: &InMemDicomObject, tag: Tag) -> String {
    crate::values::text(object, tag)
}

fn answers(side: &Side) -> Answers {
    Answers {
        shared: side.service.shared().clone(),
        receives: true,
    }
}

fn caller(ae_title: &str) -> Caller {
    Caller {
        ae_title: ae_title.into(),
        address: "127.0.0.1:5000".parse().unwrap(),
    }
}

type Keys<'a> = &'a [(Tag, VR, &'a str)];

fn question(root: Root, level: &str, keys: Keys<'_>, retrieve: bool) -> Question {
    let mut object = InMemDicomObject::new_empty();
    set(&mut object, tags::QUERY_RETRIEVE_LEVEL, VR::CS, level);
    for (tag, vr, value) in keys {
        set(&mut object, *tag, *vr, value);
    }
    Question::read(root, &object, retrieve).unwrap()
}

/// Without the network between.
fn ask(side: &Side, root: Root, level: &str, keys: Keys<'_>) -> Vec<Match> {
    let mut all = Vec::new();
    let status = answers(side).find(
        &caller("ASKER"),
        &question(root, level, keys, false),
        &mut |m| {
            all.push(m);
            ControlFlow::Continue(())
        },
        &CancellationToken::new(),
    );
    assert_eq!(status, Status::SUCCESS);
    all
}

fn found(side: &Side, root: Root, level: &str, keys: Keys<'_>, told: Tag) -> Vec<String> {
    let all = ask(side, root, level, keys);
    let mut all: Vec<_> = all.iter().map(|m| text(&m.object, told)).collect();
    all.sort();
    all
}

#[test]
fn studies_are_found_by_every_key() {
    let side = filled();
    let uid = tags::STUDY_INSTANCE_UID;
    let [one, two, three] = [1, 2, 3].map(study_uid);
    let modality = tags::MODALITIES_IN_STUDY;
    let cases: &[(Keys<'_>, &[&String])] = &[
        (&[], &[&one, &two, &three]),
        (&[(tags::PATIENT_NAME, VR::PN, "test*")], &[&one, &two]),
        (&[(tags::PATIENT_NAME, VR::PN, "muller^jorg")], &[&three]),
        (&[(tags::PATIENT_NAME, VR::PN, "Test")], &[]),
        (&[(tags::PATIENT_ID, VR::LO, "ID?")], &[&one, &two, &three]),
        (&[(tags::PATIENT_ID, VR::LO, "ID3")], &[&three]),
        (
            &[(tags::PATIENT_BIRTH_DATE, VR::DA, "-19700102")],
            &[&three],
        ),
        (
            &[(tags::STUDY_DATE, VR::DA, "20240101-20241231")],
            &[&one, &three],
        ),
        (&[(tags::STUDY_DATE, VR::DA, "20250301")], &[&two]),
        (&[(tags::STUDY_TIME, VR::TM, "10-11")], &[&two]),
        (&[(tags::ACCESSION_NUMBER, VR::SH, "a-3/7")], &[&three]),
        (&[(tags::ACCESSION_NUMBER, VR::SH, "*-3*")], &[&three]),
        (&[(tags::STUDY_DESCRIPTION, VR::LO, "*left")], &[&two]),
        (
            &[(tags::REFERRING_PHYSICIAN_NAME, VR::PN, "ward*")],
            &[&three],
        ),
        (&[(tags::INSTITUTION_NAME, VR::LO, "clinic")], &[&three]),
        (&[(modality, VR::CS, "SR")], &[&one]),
        (&[(modality, VR::CS, "MR\\SR")], &[&one, &two]),
        (&[(tags::MODALITY, VR::CS, "MR")], &[&two]),
        (&[(uid, VR::UI, &two)], &[&two]),
        (&[(uid, VR::UI, "1.2.3")], &[]),
        (
            &[(tags::NUMBER_OF_STUDY_RELATED_INSTANCES, VR::IS, "4")],
            &[&one],
        ),
    ];
    for (keys, expected) in cases {
        let all = found(&side, Root::Study, "STUDY", keys, uid);
        assert_eq!(all.iter().collect::<Vec<_>>(), *expected, "{keys:?}");
    }
    let several = format!("{one}\\{three}");
    let all = found(&side, Root::Study, "STUDY", &[(uid, VR::UI, &several)], uid);
    assert_eq!(all, [one, three]);
    // A date that is none is no search for all.
    let wrong = question(
        Root::Study,
        "STUDY",
        &[(tags::STUDY_DATE, VR::DA, "2024")],
        false,
    );
    let status = answers(&side).find(
        &caller("ASKER"),
        &wrong,
        &mut |_| panic!("nothing is found"),
        &CancellationToken::new(),
    );
    assert_eq!(status, Status::DATASET_MISMATCH);
}

#[test]
fn answers_have_what_was_asked_for() {
    let side = filled();
    side.answer("OURS");
    let study = study_uid(1);
    let all = ask(
        &side,
        Root::Study,
        "STUDY",
        &[
            (tags::STUDY_INSTANCE_UID, VR::UI, &study),
            (tags::PATIENT_NAME, VR::PN, ""),
            (tags::PATIENT_SEX, VR::CS, ""),
            (tags::NUMBER_OF_STUDY_RELATED_SERIES, VR::IS, ""),
            (tags::NUMBER_OF_STUDY_RELATED_INSTANCES, VR::IS, ""),
            (tags::MODALITIES_IN_STUDY, VR::CS, ""),
        ],
    );
    let answer = &all[0].object;
    assert!(all[0].complete);
    let expected = [
        (tags::QUERY_RETRIEVE_LEVEL, "STUDY"),
        (tags::RETRIEVE_AE_TITLE, "OURS"),
        (tags::MODALITIES_IN_STUDY, "CT\\SR"),
        (tags::PATIENT_NAME, "Test^Patient1"),
        (tags::PATIENT_SEX, ""),
        (tags::STUDY_INSTANCE_UID, study.as_str()),
        (tags::NUMBER_OF_STUDY_RELATED_SERIES, "2"),
        (tags::NUMBER_OF_STUDY_RELATED_INSTANCES, "4"),
    ];
    for (tag, value) in expected {
        assert_eq!(text(answer, tag), value, "{tag}");
    }
    assert_eq!(answer.iter().count(), expected.len());
    // What is not known here is left out, and the status says so.
    let odd = [(tags::PATIENT_WEIGHT, VR::DS, "70")];
    let all = ask(&side, Root::Study, "STUDY", &odd);
    assert_eq!(all.len(), 3);
    assert!(
        all.iter()
            .all(|m| !m.complete && m.object.get(tags::PATIENT_WEIGHT).is_none())
    );

    let of = |level, keys: Keys<'_>, told| found(&side, Root::Study, level, keys, told);
    let study_key = (tags::STUDY_INSTANCE_UID, VR::UI, study.as_str());
    let series = [series_uid(1, 1), series_uid(1, 2)];
    assert_eq!(
        of("SERIES", &[study_key], tags::SERIES_INSTANCE_UID),
        series
    );
    let count = tags::NUMBER_OF_SERIES_RELATED_INSTANCES;
    assert_eq!(
        of("SERIES", &[study_key, (count, VR::IS, "")], count),
        ["1", "3"]
    );
    let reports = [study_key, (tags::MODALITY, VR::CS, "SR")];
    assert_eq!(
        of("SERIES", &reports, tags::SERIES_INSTANCE_UID),
        series[1..]
    );
    let first = [study_key, (tags::SERIES_INSTANCE_UID, VR::UI, &series[0])];
    let images = [1, 2, 3].map(|n| sop_uid(1, 1, n));
    assert_eq!(of("IMAGE", &first, tags::SOP_INSTANCE_UID), images);
    let second = [first[0], first[1], (tags::INSTANCE_NUMBER, VR::IS, "2")];
    assert_eq!(of("IMAGE", &second, tags::SOP_INSTANCE_UID), images[1..2]);
    let rows = [first[0], first[1], (tags::ROWS, VR::US, "")];
    assert_eq!(of("IMAGE", &rows, tags::ROWS), ["8", "8", "8"]);
}

#[test]
fn patients_are_found_once_each() {
    let side = filled();
    let of = |level, keys: Keys<'_>, told| found(&side, Root::Patient, level, keys, told);
    let name = [(tags::PATIENT_NAME, VR::PN, "")];
    let names = of("PATIENT", &name, tags::PATIENT_NAME);
    assert_eq!(names, ["Müller^Jörg", "Test^Patient1"]);
    let id = |id| [(tags::PATIENT_ID, VR::LO, id)];
    assert_eq!(of("PATIENT", &id("ID1"), tags::PATIENT_ID), ["ID1"]);
    let uid = tags::STUDY_INSTANCE_UID;
    assert_eq!(of("STUDY", &id("ID1"), uid), [study_uid(1), study_uid(2)]);
    // Here it names one patient, so it is taken as it is.
    assert!(of("STUDY", &id("id1"), uid).is_empty());
    // The study is of somebody else.
    let third = study_uid(3);
    let keys = [id("ID1")[0], (uid, VR::UI, third.as_str())];
    assert!(of("SERIES", &keys, uid).is_empty());
    let files = |root, level, keys: Keys<'_>| {
        let question = question(root, level, keys, true);
        let files = answers(&side).files(&caller("ASKER"), &question);
        files.map(|f| f.paths.len()).unwrap()
    };
    assert_eq!(files(Root::Patient, "PATIENT", &id("ID1")), 5);
    assert_eq!(files(Root::Patient, "PATIENT", &id("id1")), 0);
    assert_eq!(files(Root::Patient, "STUDY", &keys), 0);
    assert_eq!(files(Root::Study, "STUDY", &keys[1..]), 1);
}

/// Meier and Maier with one ID and one day of birth, and Meyer with another ID: three patients
/// that the user has joined to one person.
fn joined() -> Side {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let mut paths = Vec::new();
    for (study, name, id) in [
        (1, "Meier^Hanna", "M-1"),
        (2, "Maier^Hanna", "M-1"),
        (3, "Meyer^Hanna", "OLD-7"),
        (4, "Meier^Hanna", "M-1"),
    ] {
        for image in 1..=study {
            let mut object = slice(study, 1, image);
            set(&mut object, tags::PATIENT_NAME, VR::PN, name);
            set(&mut object, tags::PATIENT_ID, VR::LO, id);
            set(&mut object, tags::PATIENT_BIRTH_DATE, VR::DA, "19610517");
            let file = format!("{study}-{image}");
            paths.push(write(dir.path(), &file, &object, EXPLICIT));
        }
    }
    side.import(&paths);
    let patients = [1, 2, 3].map(|n| {
        let found = side.library.studies_by_study_instance_uid(&study_uid(n));
        let study = found.unwrap()[0].id;
        side.library.spellings(study).unwrap()[0].patient
    });
    side.library.join_patients(&patients).unwrap();
    let one = side.library.studies(&StudyQuery {
        one_of_each_patient: true,
        ..StudyQuery::default()
    });
    assert_eq!(one.unwrap().rows.len(), 1);
    side
}

/// Joining is for the user of this program: whoever asks finds what the files say.
#[test]
fn joined_patients_are_found_by_their_own_names() {
    let side = joined();
    let [meier, maier] = ["Meier^Hanna", "Maier^Hanna"].map(|n| (n, "M-1"));
    let meyer = ("Meyer^Hanna", "OLD-7");
    let name = |value| (tags::PATIENT_NAME, VR::PN, value);
    let id = |value| (tags::PATIENT_ID, VR::LO, value);
    let born = |value| (tags::PATIENT_BIRTH_DATE, VR::DA, value);
    type Who = (&'static str, &'static str);
    let cases: &[(Keys<'_>, &[Who], &[u32])] = &[
        (&[name(meier.0), id(""), born("")], &[meier], &[1, 4]),
        (&[name("maier*"), id(""), born("")], &[maier], &[2]),
        (&[name(meyer.0), id(""), born("")], &[meyer], &[3]),
        (&[name(meier.0), id("OLD-7"), born("")], &[], &[]),
        // One line for each spelling: the names are what tells them apart for who asks.
        (
            &[name(""), id("M-1"), born("")],
            &[maier, meier],
            &[1, 2, 4],
        ),
        (&[name(""), id("OLD-7"), born("")], &[meyer], &[3]),
        (
            &[name("*hanna"), id(""), born("19610517")],
            &[maier, meier, meyer],
            &[1, 2, 3, 4],
        ),
    ];
    let own = |study: &str| match study.rsplit('.').next().unwrap() {
        "2" => maier,
        "3" => meyer,
        _ => meier,
    };
    for (keys, patients, studies) in cases {
        let who = |m: &Match| {
            assert_eq!(text(&m.object, tags::PATIENT_BIRTH_DATE), "19610517");
            let told = |tag| text(&m.object, tag);
            (told(tags::PATIENT_NAME), told(tags::PATIENT_ID))
        };
        let all = ask(&side, Root::Patient, "PATIENT", keys);
        let mut all: Vec<_> = all.iter().map(who).collect();
        all.sort();
        let expected: Vec<_> = patients.iter().map(|w| (w.0.into(), w.1.into())).collect();
        assert_eq!(all, expected, "{keys:?}");

        let uid = tags::STUDY_INSTANCE_UID;
        let mut roots = vec![Root::Study];
        // Below a patient the ID has to be there.
        roots.extend((!keys[1].2.is_empty()).then_some(Root::Patient));
        for root in roots {
            let with: Vec<_> = keys.iter().copied().chain([(uid, VR::UI, "")]).collect();
            let mut found = Vec::new();
            for m in ask(&side, root, "STUDY", &with) {
                let study = text(&m.object, uid);
                assert_eq!(who(&m), (own(&study).0.into(), own(&study).1.into()));
                found.push(study);
            }
            found.sort();
            let expected: Vec<_> = studies.iter().map(|n| study_uid(*n)).collect();
            assert_eq!(found, expected, "{keys:?}");
        }
    }
}

/// Only the studies that the name, the ID and the day of birth of the request all cover.
#[test]
fn joined_patients_are_fetched_by_their_own_names() {
    let side = joined();
    let files = |root, level, keys: Keys<'_>| {
        let question = question(root, level, keys, true);
        let files = answers(&side).files(&caller("ASKER"), &question).unwrap();
        let of = |path: &PathBuf| {
            let object = dicom_object::open_file(path).unwrap();
            text(&object, tags::PATIENT_NAME)
        };
        let mut names: Vec<_> = files.paths.iter().map(of).collect();
        names.sort();
        let count = names.len();
        names.dedup();
        (names.join(" "), count)
    };
    let name = |value| (tags::PATIENT_NAME, VR::PN, value);
    let id = |value| (tags::PATIENT_ID, VR::LO, value);
    let born = |value| (tags::PATIENT_BIRTH_DATE, VR::DA, value);
    let nothing = (String::new(), 0);
    for (keys, expected) in [
        (vec![id("M-1"), name("Meier^Hanna")], ("Meier^Hanna", 5)),
        (vec![id("M-1"), name("MAIER*")], ("Maier^Hanna", 2)),
        (vec![id("M-1"), name("Meier")], ("", 0)),
        (vec![id("OLD-7")], ("Meyer^Hanna", 3)),
        (vec![id("OLD-7"), name("Meier^Hanna")], ("", 0)),
        (
            vec![id("M-1"), born("19610517")],
            ("Maier^Hanna Meier^Hanna", 7),
        ),
        (vec![id("M-1"), born("19610518")], ("", 0)),
        // The ID alone names all who have it, joined or not.
        (vec![id("M-1"), name("")], ("Maier^Hanna Meier^Hanna", 7)),
    ] {
        let got = files(Root::Patient, "PATIENT", &keys);
        assert_eq!((got.0.as_str(), got.1), expected, "{keys:?}");
    }
    let second = study_uid(2);
    let study = (tags::STUDY_INSTANCE_UID, VR::UI, second.as_str());
    let maier = ("Maier^Hanna".to_owned(), 2);
    assert_eq!(files(Root::Study, "STUDY", &[study]), maier);
    for root in [Root::Study, Root::Patient] {
        let with = |value| [id("M-1"), study, name(value)];
        assert_eq!(files(root, "STUDY", &with("Maier^Hanna")), maier);
        assert_eq!(files(root, "STUDY", &with("Meier^Hanna")), nothing);
    }
    let of_other = [id("OLD-7"), study];
    assert_eq!(files(Root::Patient, "STUDY", &of_other), nothing);
}

#[test]
fn texts_come_in_a_character_set_that_the_node_has() {
    let side = filled();
    let port = side.answer("OURS");
    side.node("asker", free_port(), "ASKER");
    let ask = |set: Option<&str>| {
        let mut query = Query::studies().returning(&[tags::PATIENT_NAME]);
        query = query.matching(tags::PATIENT_ID, "ID3");
        if let Some(set) = set {
            query = query.matching(tags::SPECIFIC_CHARACTER_SET, set);
        }
        let token = CancellationToken::new();
        let found = runtime().block_on(client(port, "ASKER").find(&query, &token));
        let found = found.unwrap();
        assert_eq!((found.matches.len(), found.status), (1, Status::SUCCESS));
        let object = &found.matches[0];
        assert_eq!(text(object, tags::PATIENT_NAME), "Müller^Jörg");
        text(object, tags::SPECIFIC_CHARACTER_SET)
    };
    assert_eq!(ask(None), "ISO_IR 192");
    assert_eq!(ask(Some("ISO_IR 100")), "ISO_IR 100");
    assert_eq!(ask(Some("ISO_IR 101")), "ISO_IR 192");
}

#[test]
fn merged_studies_are_answered_as_they_were() {
    let side = filled();
    let id = |n| {
        let all = side.library.studies_by_study_instance_uid(&study_uid(n));
        all.unwrap()[0].id
    };
    side.library.merge_studies(id(1), &[id(2), id(3)]).unwrap();
    assert_eq!(side.studies().len(), 1);
    let uid = tags::STUDY_INSTANCE_UID;
    let [one, two, three] = [1, 2, 3].map(study_uid);
    let all = found(&side, Root::Study, "STUDY", &[], uid);
    assert_eq!(all, [one.clone(), two.clone(), three.clone()]);
    for (study, objects, modalities, name) in [
        (&one, "4", "CT\\SR", "Test^Patient1"),
        (&two, "1", "MR", "Test^Patient1"),
        (&three, "1", "CT", "Müller^Jörg"),
    ] {
        let count = tags::NUMBER_OF_STUDY_RELATED_INSTANCES;
        let keys = [
            (uid, VR::UI, study.as_str()),
            (count, VR::IS, ""),
            (tags::MODALITIES_IN_STUDY, VR::CS, ""),
            (tags::PATIENT_NAME, VR::PN, ""),
        ];
        let all = ask(&side, Root::Study, "STUDY", &keys);
        assert_eq!(all.len(), 1);
        let told = |tag| text(&all[0].object, tag);
        assert_eq!(told(count), objects);
        assert_eq!(told(tags::MODALITIES_IN_STUDY), modalities);
        assert_eq!(told(tags::PATIENT_NAME), name);
        let question = question(Root::Study, "STUDY", &keys[..1], true);
        let files = answers(&side).files(&caller("ASKER"), &question);
        assert_eq!(files.unwrap().paths.len().to_string(), objects);
    }
}

fn move_to(port: u16, ae: &str, study: u32, to: &str) -> viewer_net::Result<RetrieveOutcome> {
    let target = RetrieveTarget::Study {
        study_uid: study_uid(study),
    };
    let token = CancellationToken::new();
    runtime().block_on(client(port, ae).move_to(&target, to, |_| {}, &token))
}

#[test]
fn only_nodes_get_an_answer() {
    let side = filled();
    let query = Query::studies();
    let token = CancellationToken::new();
    let ask = |port, ae| runtime().block_on(client(port, ae).find(&query, &token));
    side.node("asker", free_port(), "ASKER");
    // Receiving alone answers nobody.
    let port = side.listen("OURS");
    let refused = ask(port, "ASKER").unwrap_err();
    assert!(matches!(refused, viewer_net::Error::NoAcceptedContext));
    let mut settings = side.service.settings();
    settings.listener.enabled = false;
    side.service.set_settings(&settings).unwrap();
    wait_for("the end", || {
        side.service.listener_state() == ListenerState::Off
    });

    // Of the title, but at another place.
    let far = NodeConfig::new("far", "192.0.2.1", 104, "FAR");
    side.service.add_node(&far).unwrap();
    let port = side.answer("OURS");
    assert_eq!(ask(port, "ASKER").unwrap().matches.len(), 3);
    for stranger in ["STRANGER", "FAR", "asker"] {
        let refused = ask(port, stranger).unwrap_err();
        let expected = viewer_net::Rejection::CallingAeNotRecognized;
        assert!(matches!(refused, viewer_net::Error::Rejected(r) if r == expected));
    }
    let log = side.activity(ActivityKind::Answer);
    let refused = log.iter().find(|a| a.node.is_none()).unwrap();
    assert_eq!(refused.reason, Some(Reason::UnknownNode));
    assert_eq!(refused.counts.failed, 3);
    wait_for("the log", || {
        let log = side.activity(ActivityKind::Answer);
        log.iter()
            .any(|a| a.node.as_deref() == Some("asker") && a.counts.ok == 3)
    });
    // Who may ask sends nothing by that.
    let dir = tempfile::tempdir().unwrap();
    let token = CancellationToken::new();
    let files = write_study(dir.path(), 9, 1);
    let sender = client(port, "ASKER");
    let sent = runtime().block_on(sender.store(&files, None, |_| {}, &token));
    assert_eq!(sent.unwrap().items[0].outcome, StoreOutcome::NotAccepted);
    assert_eq!(side.studies().len(), 3);
    // The node is deleted: at once, without a restart.
    let nodes = side.service.nodes().unwrap();
    let asker = nodes.iter().find(|n| n.config.ae_title == "ASKER").unwrap();
    side.service.remove_node(asker.id).unwrap();
    assert!(ask(port, "ASKER").is_err());
}

/// While it receives as well, strangers get in, and may only send.
#[test]
fn a_refused_search_is_in_the_log_and_sending_is_not() {
    let side = filled();
    side.node("asker", free_port(), "ASKER");
    side.listen("OURS");
    let port = side.answer("OURS");
    let dir = tempfile::tempdir().unwrap();
    let files = write_study(dir.path(), 9, 2);
    assert_eq!(statuses(&store(port, "SENDER", &files)), [0, 0]);
    let echo = client(port, "SENDER");
    let token = CancellationToken::new();
    runtime().block_on(echo.echo(&token)).unwrap();
    let refused = runtime().block_on(client(port, "SECRETNAME").find(&Query::studies(), &token));
    let refused = refused.unwrap_err();
    assert!(matches!(refused, viewer_net::Error::NoAcceptedContext));
    let ours = || side.activity(ActivityKind::Answer);
    wait_for("the line", || !ours().is_empty());
    let found = runtime().block_on(client(port, "ASKER").find(&Query::studies(), &token));
    assert!(!found.unwrap().matches.is_empty());
    wait_for("the answer", || ours().len() == 2);
    let log = ours();
    let refused = log.iter().find(|a| a.node.is_none()).unwrap();
    assert_eq!(refused.reason, Some(Reason::UnknownNode));
    // Neither the sender nor the test of the connection.
    assert_eq!((refused.counts.failed, refused.counts.ok), (1, 0));
    assert!(!format!("{:?}", side.service.activity(100)).contains("SECRETNAME"));
}

/// The certificate opens the connection, and the list says who is answered on it.
#[test]
fn answers_over_tls_need_the_certificate_and_the_list() {
    let (side, dir) = (filled(), tempfile::tempdir().unwrap());
    let (ca, identity) = super::tls::certificates(dir.path());
    let mut settings = side.service.settings();
    settings.listener.tls = Some(ListenerTls {
        identity: identity.clone(),
        client_roots: Some(ca.clone()),
    });
    side.service.set_settings(&settings).unwrap();
    side.node("asker", free_port(), "ASKER");
    let port = side.answer("OURS");
    let ask = |ae: &str, identity: Option<&TlsIdentity>| {
        let mut node = NodeConfig::new("us", "127.0.0.1", port, "OURS");
        node.tls = Some(NodeTls {
            roots: Some(ca.clone()),
            identity: identity.cloned(),
            server_name: None,
        });
        let client = crate::net::client(ae, &node).unwrap();
        let token = CancellationToken::new();
        let query = Query::studies();
        runtime().block_on(client.find(&query, &token))
    };
    assert_eq!(ask("ASKER", Some(&identity)).unwrap().matches.len(), 3);
    let failed = |e: viewer_net::Error| Reason::of(&e);
    assert_eq!(failed(ask("ASKER", None).unwrap_err()), Reason::TlsRefused);
    // The certificate alone does not do.
    let stranger = ask("STRANGER", Some(&identity)).unwrap_err();
    let expected = viewer_net::Rejection::CallingAeNotRecognized;
    assert!(matches!(stranger, viewer_net::Error::Rejected(r) if r == expected));
    // Without encryption nobody gets anything.
    let token = CancellationToken::new();
    let plain = runtime().block_on(client(port, "ASKER").find(&Query::studies(), &token));
    assert!(plain.is_err());
}

#[test]
fn a_node_is_known_by_the_name_of_its_computer() {
    let side = Side::new();
    let named = NodeConfig::new("named", "localhost", 104, "NAMED");
    side.service.add_node(&named).unwrap();
    assert!(answers(&side).knows(&caller("NAMED")));
    let mut far = caller("NAMED");
    far.address = "192.0.2.1:5000".parse().unwrap();
    assert!(!answers(&side).knows(&far));
    // As a socket for both kinds of addresses shows it.
    far.address = "[::ffff:127.0.0.1]:5000".parse().unwrap();
    assert!(answers(&side).knows(&far));
}

#[test]
fn images_are_moved_to_nodes_of_the_list_only() {
    let (side, sink) = (filled(), Sink::new());
    side.node("asker", sink.port, "ASKER");
    let port = side.answer("OURS");
    let moved = move_to(port, "ASKER", 1, "ASKER").unwrap();
    assert_eq!(moved.status, Status::SUCCESS);
    assert_eq!((moved.sub_operations.completed, sink.count()), (Some(4), 4));
    let unknown = Status::MOVE_DESTINATION_UNKNOWN;
    assert_eq!(move_to(port, "ASKER", 1, "OTHER").unwrap().status, unknown);

    // One that nothing is sent to.
    let mut quiet = NodeConfig::new("quiet", "127.0.0.1", sink.port, "QUIET");
    quiet.for_send = false;
    let quiet_id = side.service.add_node(&quiet).unwrap();
    assert_eq!(move_to(port, "ASKER", 1, "QUIET").unwrap().status, unknown);
    quiet.for_send = true;
    side.service.update_node(quiet_id, &quiet).unwrap();
    let moved = move_to(port, "ASKER", 2, "QUIET").unwrap();
    assert_eq!((moved.status, sink.count()), (Status::SUCCESS, 5));

    // Two with one title: the one that asks, or nobody.
    let twin = NodeConfig::new("twin", "192.0.2.1", 104, "ASKER");
    side.service.add_node(&twin).unwrap();
    let moved = move_to(port, "ASKER", 3, "ASKER").unwrap();
    assert_eq!((moved.status, sink.count()), (Status::SUCCESS, 6));
    let twin = NodeConfig::new("twin 2", "192.0.2.1", 104, "QUIET");
    side.service.add_node(&twin).unwrap();
    let moved = move_to(port, "ASKER", 3, "QUIET").unwrap();
    assert_eq!((moved.status, sink.count()), (Status::SUCCESS, 7));
    let twin = NodeConfig::new("twin 3", "127.0.0.1", 104, "QUIET");
    side.service.add_node(&twin).unwrap();
    assert_eq!(move_to(port, "ASKER", 3, "QUIET").unwrap().status, unknown);
    assert_eq!(sink.count(), 7);

    // Nothing is no error.
    let moved = move_to(port, "ASKER", 77, "ASKER").unwrap();
    assert_eq!(moved.status, Status::SUCCESS);
    wait_for("the log", || {
        let log = side.activity(ActivityKind::Deliver);
        let unknown = Some(Reason::UnknownDestination);
        log.iter().map(|a| a.counts.ok).sum::<u32>() == 7
            && log.iter().any(|a| a.reason == unknown)
            && log.iter().all(|a| a.node.as_deref() == Some("asker"))
    });
}

/// Two of these programs, one asking the other.
#[test]
fn another_viewer_searches_and_fetches() {
    let (theirs, ours) = (filled(), Side::new());
    // Both take and answer over one port.
    let ours_port = ours.listen("OURS");
    let port = theirs.listen("THEIRS");
    let mut settings = theirs.service.settings();
    settings.listener.answers = true;
    theirs.service.set_settings(&settings).unwrap();
    theirs.node("ours", ours_port, "OURS");
    let mut node = NodeConfig::new("theirs", "127.0.0.1", port, "THEIRS");
    let id = ours.service.add_node(&node).unwrap();
    wait_for("the answers", || {
        let job = ours.service.query(&[id], &StudySearch::default()).unwrap();
        job.events
            .iter()
            .filter(|e| matches!(e, QueryEvent::Study(..)))
            .count()
            == 3
    });
    let fetch = |study: u32, series: Option<u32>| {
        let request = RetrieveRequest {
            study_instance_uid: study_uid(study),
            series_instance_uid: series.map(|s| series_uid(study, s)),
            expected: None,
            patient: None,
        };
        let job = ours.service.retrieve(id, &request).unwrap();
        job.wait().unwrap()
    };
    let got = fetch(1, Some(1));
    assert_eq!((got.end, got.counts.received), (RetrieveEnd::Complete, 3));
    node.retrieve = RetrieveMethod::Move;
    ours.service.update_node(id, &node).unwrap();
    let got = fetch(1, None);
    assert_eq!((got.end, got.counts.received), (RetrieveEnd::Complete, 4));
    assert_eq!(ours.image_count(), 4);

    // For C-MOVE it is not enough that ours answers others.
    let mut settings = ours.service.settings();
    settings.listener.enabled = false;
    settings.listener.answers = true;
    ours.service.set_settings(&settings).unwrap();
    ours.wait_listening();
    let request = RetrieveRequest {
        study_instance_uid: study_uid(2),
        series_instance_uid: None,
        expected: None,
        patient: None,
    };
    let refused = ours.service.retrieve(id, &request);
    assert!(matches!(refused, Err(Error::ListenerOff)));
}

/// Compressed files go as they are, or uncompressed to who takes nothing else.
#[test]
fn compressed_images_are_got_by_everybody() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let path = write(
        dir.path(),
        "rle",
        &super::transcode::rle_slice(1, 1),
        super::transcode::RLE,
    );
    side.import(&[path]);
    side.node("asker", free_port(), "ASKER");
    let port = side.answer("OURS");
    let study_uid = side.studies()[0].study_instance_uid.clone().unwrap();
    for (n, compressed) in [vec![], vec![uids::RLE_LOSSLESS.to_owned()]]
        .into_iter()
        .enumerate()
    {
        let storage = StorageConfig::new(dir.path().join(n.to_string()));
        let expected = compressed.first().cloned().unwrap_or(EXPLICIT.into());
        let options = GetOptions {
            compressed,
            ..GetOptions::default()
        };
        let handler = Arc::new(SinkHandler {
            uids: Arc::default(),
            answer: Box::new(|_| Status::SUCCESS),
            delay: Duration::ZERO,
            seen: Default::default(),
        });
        let target = RetrieveTarget::Study {
            study_uid: study_uid.clone(),
        };
        let token = CancellationToken::new();
        let got = client(port, "ASKER");
        let got = got.get(&target, &options, storage, handler, |_| {}, &token);
        assert_eq!(runtime().block_on(got).unwrap().status, Status::SUCCESS);
        let got = files(&dir.path().join(n.to_string()));
        let info = dicom_object::open_file(&got[0]).unwrap();
        assert_eq!(info.meta().transfer_syntax(), expected);
    }
}

/// With a program that shares no code with this one:
/// `PYNETDICOM_PYTHON=… cargo test -p viewer-pacs -- --ignored pynetdicom`
#[test]
#[ignore = "needs a Python with pynetdicom"]
fn pynetdicom_searches_and_fetches() {
    let side = filled();
    let port = side.answer("OURS");
    let target = free_port();
    side.node("asker", target, "ASKER");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/pynetdicom_asks.py");
    let mut asks = Command::new(std::env::var("PYNETDICOM_PYTHON").unwrap())
        .args(["-I", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = asks.stdin.take().unwrap();
    writeln!(
        stdin,
        "{port} {target} {}",
        study_uid(1).strip_suffix(".1").unwrap()
    )
    .unwrap();
    drop(stdin);
    let mut said = String::new();
    let mut stdout = asks.stdout.take().unwrap();
    stdout.read_to_string(&mut said).unwrap();
    assert!(asks.wait().unwrap().success(), "{said}");
    let said: Vec<&str> = said.lines().collect();
    assert_eq!(
        said,
        [
            "echo 0000",
            "study root STUDY: 1 2 3, 0000",
            "study root STUDY Müller^Jörg: 3, 0000",
            "study root SERIES: 1.1 1.2, 0000",
            "study root IMAGE: 1.1.1 1.1.2 1.1.3, 0000",
            "patient root PATIENT: ID1 ID3, 0000",
            "patient root STUDY: 1 2, 0000",
            "patient root SERIES: 1.1 1.2, 0000",
            "patient root IMAGE: 1.1.1 1.1.2 1.1.3, 0000",
            "series without a study: , A900",
            "study root move: 0000 completed 4 failed 0 warning 0, by ASKER, 1.1.1 1.1.2 1.1.3 1.2.1",
            "patient root move: 0000 completed 5 failed 0 warning 0, by ASKER, 1.1.1 1.1.2 1.1.3 1.2.1 2.1.1",
            "patient root move of a name: 0000 completed 5 failed 0 warning 0, by ASKER, 1.1.1 1.1.2 1.1.3 1.2.1 2.1.1",
            "patient root move of another name: 0000 completed 0 failed 0 warning 0, by , ",
            "move elsewhere: A801",
            "study root get: 0000 completed 3 failed 0 warning 0, 1.1.1 1.1.2 1.1.3",
            "patient root get: 0000 completed 1 failed 0 warning 0, 1.1.2",
            "get with a refusal: B000 completed 2 failed 1 warning 0, failed 1.1.2",
            "get all refused: A702 completed 0 failed 3 warning 0, failed 1.1.1 1.1.2 1.1.3",
            "cancelled get: FE00 completed 1 failed 0 warning 0, 2 left",
            "store: refused",
            "stranger: refused",
        ]
    );
}
