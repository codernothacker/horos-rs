//! What is found for an order, and that nobody is shown anything without being asked.

use super::*;
use crate::app::App;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;

fn program(folder: &Path) -> Program {
    let mut p = with_studies(folder);
    app(&mut p).report = None;
    p
}

fn control(a: &App) -> &Control {
    &a.features.control
}

fn with<R>(p: &mut Program, work: impl FnOnce(&mut Control, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| work(&mut f.control, cx));
    done.expect("the library is open")
}

fn rows(p: &mut Program) -> Vec<StudyRow> {
    let library = app(p).library().unwrap();
    library.studies(&StudyQuery::default()).unwrap().rows
}

fn study(patient_id: &str, uid: &str) -> Order {
    Order::Study {
        patient_id: patient_id.into(),
        study_id: String::new(),
        study_uid: uid.into(),
        accession_number: String::new(),
    }
}

#[test]
fn only_what_fits_exactly() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let rows = rows(&mut p);
    let (first, other) = (&rows[0], rows.iter().find(|r| r.patient != rows[0].patient));
    let other = other.expect("two patients");
    let uid = first.study_instance_uid.as_deref().unwrap();
    let found = |order: &Order| find(&library, order).map(|m| m.studies);
    for id in ["", first.patient_id.as_str()] {
        let studies = found(&study(id, uid)).unwrap();
        assert_eq!(studies.len(), 1);
        assert_eq!(studies[0].id, first.id);
    }
    // The study is there, but for somebody else.
    let wrong = [
        study(&other.patient_id, uid),
        study(&first.patient_id[1..], uid),
        study("", &format!("{uid}.1")),
        study("", &uid[..uid.len() - 1]),
    ];
    for order in &wrong {
        assert_eq!(found(order).unwrap_err(), NotDone::NotFound);
    }

    let series = &library.series(first.id).unwrap()[0];
    let of = |patient_id: &str| Order::Series {
        patient_id: patient_id.into(),
        series_uid: series.series_instance_uids[0].clone(),
    };
    let shown = find(&library, &of(&first.patient_id)).unwrap().show;
    assert!(
        matches!(shown, Show::Study(study, Some(id)) if study == first.id && id == series.id),
        "{shown:?}"
    );
    assert!(found(&of(&other.patient_id)).is_err());

    let of = |name: &str, id: &str| Order::Patient {
        name: name.into(),
        id: id.into(),
    };
    let all = found(&of(&first.patient_name.to_uppercase(), "")).unwrap();
    assert!(all.iter().all(|s| s.patient == first.patient));
    let family = first.patient_name.split('^').next().unwrap();
    assert!(found(&of(family, "")).is_err());
    assert!(found(&of(&first.patient_name, &other.patient_id)).is_err());
}

#[test]
fn a_link_asks_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let study = rows(&mut p)[0].clone();
    let uid = study.study_instance_uid.clone().unwrap();
    let link = format!("dicom-viewer://?methodName=DisplayStudy&StudyInstanceUID={uid}");
    // Off, as at first.
    app(&mut p).open_link(&link);
    p.run_steps(3);
    assert!(control(app(&mut p)).question.is_none());
    p.get_by_label_contains("Links are switched off");

    with(&mut p, |c, cx| {
        c.page.change(&cx.settings.control).links = true;
        c.save(cx);
    });
    app(&mut p).open_link(&link);
    until(&mut p, "question", |a| control(a).question.is_some());
    p.run_steps(2);
    p.get_by_label("Show this patient?");
    assert!(view(app(&mut p)).is_none());
    // Others wait, whatever they want.
    app(&mut p).open_link("horos://?methodName=DisplayStudy&StudyID=nothing");
    p.run_steps(3);
    assert!(matches!(&control(app(&mut p)).question, Some(Ok(_))));
    p.get_by_label("Do not show").click();
    p.run_steps(3);
    assert!(control(app(&mut p)).question.is_none());
    assert!(view(app(&mut p)).is_none());

    app(&mut p).open_link(&link);
    until(&mut p, "question", |a| control(a).question.is_some());
    p.run_steps(2);
    p.get_by_label("Show").click();
    until(&mut p, "study", |a| a.view_of(study.id).is_some());

    app(&mut p).open_link("dicom-viewer://?methodName=DisplayStudy&StudyInstanceUID=1.2.3");
    until(&mut p, "question", |a| control(a).question.is_some());
    p.run_steps(2);
    p.get_by_label("The library has nothing that fits it.");
    p.get_by_label("Close").click();
    p.run_steps(2);
    app(&mut p).open_link("dicom-viewer://?methodName=Delete");
    p.run_steps(2);
    p.get_by_label_contains("A link was not understood");
}

/// On another thread, as the answer comes when a frame was drawn.
/// The number of one patient is a part of that of another.
#[test]
fn the_list_shows_what_was_meant() {
    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("numbers");
    std::fs::create_dir(&data).unwrap();
    for (name, mut bytes) in make_test_data::pacs::archive() {
        for (old, new) in [(b"EX-2010 ", b"12      "), (b"EX-2011 ", b"3123    ")] {
            while let Some(at) = bytes.windows(8).position(|w| w == old) {
                bytes[at..at + 8].copy_from_slice(new);
            }
        }
        std::fs::write(data.join(name.replace('/', "-")), bytes).unwrap();
    }
    let mut p = program(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let job = library.import(vec![data], Default::default()).unwrap();
    assert_eq!(job.wait().unwrap().failed, 0);
    let all = rows(&mut p).len();
    let of = |id: &str| {
        let rows = library.studies(&StudyQuery::default()).unwrap().rows;
        let rows = rows.into_iter().filter(|r| r.patient_id == id);
        rows.map(|r| r.id).collect::<Vec<_>>()
    };
    assert!(!of("12").is_empty() && !of("3123").is_empty());

    with(&mut p, |c, cx| {
        c.page.change(&cx.settings.control).links = true;
        c.save(cx);
    });
    let link = "dicom-viewer://?methodName=DisplayStudyListByPatientId&PatientID=12";
    app(&mut p).open_link(link);
    until(&mut p, "question", |a| control(a).question.is_some());
    p.run_steps(2);
    p.get_by_label("Show").click();
    let wanted = of("12").len() as u64;
    let total = |a: &App| a.browser.total().map(u64::from);
    until(&mut p, "list", |a| total(a) == Some(wanted));
    p.run_steps(3);
    assert_eq!(app(&mut p).browser.only(), Some(&of("12")[..]));

    // It is seen why there are so few, and taken away there.
    p.get_by_label("Remove filter What another program asked for")
        .click();
    until(&mut p, "all", |a| total(a) == Some(all as u64));
}

fn call(
    address: SocketAddr,
    token: &str,
    method: &str,
    name: &str,
    value: &str,
) -> Receiver<String> {
    let body = format!(
        "<methodCall><methodName>{method}</methodName><params><param><value><struct><member>\
         <name>{name}</name><value><string>{value}</string></value></member></struct></value>\
         </param></params></methodCall>"
    );
    let text = format!(
        "POST /RPC2 HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: text/xml\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let (sender, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).unwrap();
        sender.send(out).unwrap();
    });
    answer
}

#[test]
fn a_program_with_the_token() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    assert!(control(app(&mut p)).server.is_none());
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    with(&mut p, |c, cx| {
        let form = c.page.change(&cx.settings.control);
        (form.calls, form.port) = (true, port.to_string());
        c.save(cx);
    });
    let address = control(app(&mut p)).page.runs.clone().unwrap().unwrap();
    assert!(address.ip().is_loopback() && address.port() == port);
    let token = with(&mut p, |_, cx| cx.settings.control.token.open()).unwrap();
    // It is not in what is written down where nothing encrypts it.
    if !cfg!(windows) {
        let text = with(&mut p, |_, cx| serde_json::to_string(cx.settings).unwrap());
        assert!(!text.contains(&token));
    }
    let study = rows(&mut p)[0].clone();
    let uid = study.study_instance_uid.clone().unwrap();
    let answer = |p: &mut Program, all: &Receiver<String>| {
        let began = std::time::Instant::now();
        loop {
            p.step();
            match all.try_recv() {
                Ok(text) => return text,
                Err(_) => assert!(began.elapsed().as_secs() < 30),
            }
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
    };
    let ask = call(
        address,
        "0123456789abcdef0123456789abcdef",
        "DisplayStudy",
        "StudyInstanceUID",
        &uid,
    );
    assert!(answer(&mut p, &ask).starts_with("HTTP/1.1 401 "));
    assert!(view(app(&mut p)).is_none());
    let ask = call(address, &token, "DisplayStudy", "StudyInstanceUID", &uid);
    let text = answer(&mut p, &ask);
    assert!(
        text.contains(&uid) && text.contains("<string>0</string>"),
        "{text}"
    );
    until(&mut p, "study", |a| a.view_of(study.id).is_some());
    let ask = call(
        address,
        &token,
        "DisplayStudyListByPatientId",
        "PatientID",
        &study.patient_id,
    );
    assert!(answer(&mut p, &ask).contains(&uid));
    until(&mut p, "list", |a| a.browser.total().is_some_and(|n| n < 3));
    // Nobody was asked, so it is said, and without the patient.
    p.run_steps(2);
    let said = app(&mut p).notice.clone().unwrap();
    assert!(said.contains("Another program") && !said.contains(&study.patient_id));

    with(&mut p, |c, cx| {
        c.page.change(&cx.settings.control).calls = false;
        c.save(cx);
    });
    assert!(TcpStream::connect(address).is_err());
}
