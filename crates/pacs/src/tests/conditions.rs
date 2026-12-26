//! Conditions that a node may ignore, and searches kept under a name.

use super::peer::*;
use super::*;
use crate::{Born, Condition, OwnKey, SavedSearch};

fn text(object: &InMemDicomObject, tag: Tag) -> String {
    crate::values::text(object, tag)
}

const COMMENTS: Tag = Tag(0x0032, 0x4000);
const STATUS: Tag = Tag(0x4008, 0x0212);

fn row(study: u32, more: &[(Tag, VR, &str)]) -> InMemDicomObject {
    let mut row = InMemDicomObject::new_empty();
    set(
        &mut row,
        tags::STUDY_INSTANCE_UID,
        VR::UI,
        &study_uid(study),
    );
    for (tag, vr, value) in more {
        set(&mut row, *tag, *vr, value);
    }
    row
}

/// The unchecked conditions of each study, and of the node.
type Unchecked = (Vec<(String, Vec<Condition>)>, Vec<Condition>);

fn unchecked(job: &QueryJob) -> Unchecked {
    let (mut rows, mut all) = (Vec::new(), None);
    for event in &job.events {
        match event {
            QueryEvent::Study(_, s) => rows.push((s.study_instance_uid, s.unchecked)),
            QueryEvent::NodeDone { unchecked, end, .. } => {
                assert_eq!(end, QueryEnd::Complete);
                all = Some(unchecked);
            }
            QueryEvent::Series(..) => panic!("no series was asked for"),
        }
    }
    (rows, all.unwrap())
}

fn all_conditions() -> StudySearch {
    StudySearch {
        birth_date: Some("19700131".into()),
        born: Born::Before,
        referring_physician: "kumar a".into(),
        institution: "clinic north".into(),
        comments: "seen".into(),
        status: Some(2),
        own: Some((OwnKey::read("PatientAge").unwrap(), "05?Y".into())),
        ..Default::default()
    }
}

#[test]
fn a_node_is_asked_for_all_conditions_and_what_it_ignores_is_told() {
    let port = serve(|peer| {
        let (_, context, id) = peer.request().unwrap();
        assert_eq!(text(&id, tags::PATIENT_BIRTH_DATE), "-19700131");
        assert_eq!(text(&id, tags::REFERRING_PHYSICIAN_NAME), "kumar*a*");
        assert_eq!(text(&id, tags::INSTITUTION_NAME), "*clinic*north*");
        assert_eq!(text(&id, COMMENTS), "*seen*");
        assert_eq!(text(&id, STATUS), "2");
        assert_eq!(text(&id, tags::PATIENT_AGE), "05?Y");
        let good = [
            (tags::PATIENT_BIRTH_DATE, VR::DA, "19650101"),
            (tags::REFERRING_PHYSICIAN_NAME, VR::PN, "Kumar^Asha"),
            (tags::INSTITUTION_NAME, VR::LO, "The CLINIC of the North"),
            (COMMENTS, VR::LT, "not seen yet"),
            (STATUS, VR::CS, "2"),
            (tags::PATIENT_AGE, VR::AS, "055Y"),
        ];
        let mut other = good;
        other[0].2 = "19710101";
        other[1].2 = "Weber^Uwe";
        // Neither the institution nor the comments at all.
        let some = [other[0], other[1], good[4], good[5]];
        peer.matches(context, &[row(1, &good), row(2, &some), row(3, &some)]);
        peer.respond(context, FIND, 0, None, false);
        peer.end();
    });
    let side = Side::new();
    let node = side.node("node", port, "NODE");
    let job = side.service.query(&[node], &all_conditions()).unwrap();
    let missing = vec![
        Condition::Physician,
        Condition::Institution,
        Condition::Comments,
        Condition::BirthDate,
    ];
    let expected = vec![
        (study_uid(1), Vec::new()),
        (study_uid(2), missing.clone()),
        (study_uid(3), missing.clone()),
    ];
    assert_eq!(unchecked(&job), (expected, missing));
}

#[test]
fn nothing_is_asked_twice_and_only_what_can_be_searched_for() {
    let side = Side::new();
    let node = side.node("node", free_port(), "NODE");
    let wrong = |change: fn(&mut StudySearch)| {
        let mut search = StudySearch::default();
        change(&mut search);
        assert!(matches!(
            side.service.query(&[node], &search),
            Err(Error::Invalid(_))
        ));
    };
    wrong(|s| {
        s.patient_id = "7".into();
        s.own = Some((OwnKey::read("PatientID").unwrap(), "8".into()));
    });
    wrong(|s| s.birth_date = Some("1970".into()));
    // From a changed file: the level of the question.
    wrong(|s| {
        let key = r#"{"group":8,"element":82}"#;
        s.own = Some((serde_json::from_str(key).unwrap(), "IMAGE".into()));
    });
    assert!(StudySearch::default().is_everything());
    assert!(!all_conditions().is_everything());
    let only = |change: fn(&mut StudySearch)| {
        let mut search = StudySearch::default();
        change(&mut search);
        search.is_everything()
    };
    assert!(only(|s| s.comments = " * ".into()));
    assert!(only(
        |s| s.own = Some((OwnKey::read("PatientAge").unwrap(), "*".into()))
    ));
    assert!(!only(|s| s.status = Some(0)));
    assert!(!only(|s| s.institution = "a".into()));
    assert!(!only(|s| s.referring_physician = "a".into()));
}

#[test]
fn another_viewer_checks_comments_and_status() {
    let (theirs, ours, dir) = (Side::new(), Side::new(), tempfile::tempdir().unwrap());
    let first = theirs.import(&write_study(dir.path(), 1, 1));
    theirs.import(&write_study(dir.path(), 2, 1));
    theirs
        .library
        .set_study_comment(first, "please look again")
        .unwrap();
    let reviewed = viewer_library::StudyStatus::Reviewed;
    theirs.library.set_status(first, reviewed).unwrap();
    let port = theirs.listen("THEIRS");
    let mut settings = theirs.service.settings();
    settings.listener.answers = true;
    theirs.service.set_settings(&settings).unwrap();
    theirs.node("ours", free_port(), "VIEWER");
    let node = ours.node("theirs", port, "THEIRS");
    let ask = |search: &StudySearch| {
        let out = std::cell::RefCell::new(None);
        wait_for("the answer", || {
            let job = ours.service.query(&[node], search).unwrap();
            let events: Vec<_> = job.events.iter().collect();
            let failed = |e: &QueryEvent| matches!(e, QueryEvent::NodeDone { end, .. } if *end != QueryEnd::Complete);
            let uids = events.iter().filter_map(|e| match e {
                QueryEvent::Study(_, s) => {
                    assert_eq!(s.unchecked, []);
                    Some(s.study_instance_uid.clone())
                }
                _ => None,
            });
            *out.borrow_mut() = Some(uids.collect::<Vec<_>>());
            !events.iter().any(failed)
        });
        out.into_inner().unwrap()
    };
    let mut search = StudySearch {
        comments: "LOOK".into(),
        ..Default::default()
    };
    assert_eq!(ask(&search), [study_uid(1)]);
    search.status = Some(1);
    assert!(ask(&search).is_empty());
    search.status = Some(2);
    assert_eq!(ask(&search), [study_uid(1)]);
}

#[test]
fn searches_are_kept_under_their_names() {
    let side = Side::new();
    let node = side.node("node", free_port(), "NODE");
    let saved = |name: &str| SavedSearch {
        name: name.into(),
        search: all_conditions(),
        days: Some(7),
        until: Some(1),
        nodes: Some(vec![node]),
    };
    side.service.save_search(&saved("ward")).unwrap();
    side.service.save_search(&saved(" Ambulance ")).unwrap();
    // The same name for a reader.
    let other = SavedSearch {
        days: None,
        until: None,
        ..saved("WARD")
    };
    side.service.save_search(&other).unwrap();
    for wrong in ["", "  ", "a\nb", &"a".repeat(101)] {
        assert!(side.service.save_search(&saved(wrong)).is_err());
    }
    let side = side.restart();
    let expected = [saved("Ambulance"), other];
    assert_eq!(side.service.saved_searches().unwrap(), expected);
    assert!(!format!("{expected:?}").contains("kumar"));
    side.service.remove_saved("ward").unwrap();
    assert!(side.service.remove_saved("ward").is_err());
    assert_eq!(side.service.saved_searches().unwrap(), expected[..1]);
    for n in 1..200 {
        side.service.save_search(&saved(&n.to_string())).unwrap();
    }
    assert!(side.service.save_search(&saved("one more")).is_err());
    assert_eq!(side.service.saved_searches().unwrap().len(), 200);
}

/// With a program that shares no code with this one:
/// `PYNETDICOM_PYTHON=… cargo test -p viewer-pacs -- --ignored pynetdicom`
#[test]
#[ignore = "needs a Python with pynetdicom"]
fn pynetdicom_checks_some_conditions_and_ignores_another() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};

    let port = free_port();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/pynetdicom_finds.py");
    let mut finds = Command::new(std::env::var("PYNETDICOM_PYTHON").unwrap())
        .args(["-I", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(finds.stdin.take().unwrap(), "{port}").unwrap();
    let mut said = BufReader::new(finds.stdout.take().unwrap());
    let mut ready = String::new();
    said.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");

    let side = Side::new();
    let node = side.node("finder", port, "FINDER");
    let search = StudySearch {
        status: None,
        own: None,
        ..all_conditions()
    };
    let job = side.service.query(&[node], &search).unwrap();
    let ignored = vec![Condition::Institution];
    let expected = vec![("2.25.1".to_owned(), ignored.clone())];
    assert_eq!(unchecked(&job), (expected, ignored));
    let mut rest = String::new();
    said.read_to_string(&mut rest).unwrap();
    assert!(finds.wait().unwrap().success());
    assert_eq!(
        rest.trim(),
        "ReferringPhysicianName=kumar*a*|PatientBirthDate=-19700131|StudyComments=*seen*|\
         InstitutionName=*clinic*north*"
    );
}
