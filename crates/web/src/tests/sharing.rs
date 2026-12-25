//! Two libraries: one shares with a certificate that the other has confirmed, and the other
//! searches and retrieves with the nodes of `viewer-pacs`, as the program does.

use super::*;
use std::sync::atomic::AtomicBool;
use viewer_pacs::{
    NodeConfig, NodeWeb, PacsService, QueryEnd, QueryEvent, Reason, RetrieveEnd, RetrieveMethod,
    RetrieveRequest, Secret, StudySearch,
};

fn search(service: &PacsService, node: viewer_pacs::NodeId, name: &str) -> (Vec<String>, QueryEnd) {
    let search = StudySearch {
        patient_name: name.into(),
        ..StudySearch::default()
    };
    let job = service.query(&[node], &search).unwrap();
    let mut uids = Vec::new();
    for event in &job.events {
        match event {
            QueryEvent::Study(_, row) => uids.push(row.study_instance_uid),
            QueryEvent::NodeDone { end, .. } => return (uids, end),
            QueryEvent::Series(..) => {}
        }
    }
    panic!("no end")
}

#[test]
fn a_library_that_is_shared() {
    let mut house = House::new();
    let folder = tempfile::tempdir().unwrap();
    let tls = create_certificate(folder.path(), &[]).unwrap();
    house.account("friend", None, true);
    // On loopback only, so that no test opens a port to others.
    house.start(|s| {
        s.port = free_port();
        s.tls = Some(tls.clone());
    });
    let address = format!("https://127.0.0.1:{}/dicom-web", house.port);

    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path().join("library")).unwrap();
    let service = PacsService::open(library.clone()).unwrap();
    // What the other side would confirm is what the owner sees on his page.
    let time = Duration::from_secs(10);
    let shown =
        viewer_fetch::certificate_of(&address.parse().unwrap(), time, &AtomicBool::new(false));
    let shown = shown.unwrap();
    let pairs: Vec<String> = shown.iter().map(|b| format!("{b:02X}")).collect();
    assert_eq!(pairs.join(":"), fingerprint(&tls.certificate).unwrap());

    let mut web = NodeWeb::new(address);
    (web.query, web.certificate) = (true, Some(shown));
    (web.user, web.password) = ("friend".into(), Secret::new(PASSWORD).unwrap());
    let mut config = NodeConfig::new("Shared", "127.0.0.1", house.port, "");
    (config.for_send, config.retrieve) = (false, RetrieveMethod::WadoRs);
    config.web = Some(web);
    let node = service.add_node(&config).unwrap();

    let test = |config: &NodeConfig| {
        let answer = service.test_node(config).unwrap();
        answer.recv_timeout(Duration::from_secs(20)).unwrap()
    };
    assert_eq!(test(&config), Ok(()));
    let (uids, end) = search(&service, node, "");
    assert_eq!((uids.len(), end), (3, QueryEnd::Complete));
    let (uids, end) = search(&service, node, "test patient3");
    assert_eq!((uids, end), (vec![study_uid(3)], QueryEnd::Complete));

    let what = |study| RetrieveRequest {
        study_instance_uid: study_uid(study),
        series_instance_uid: None,
        expected: Some(2),
        patient: None,
    };
    let fetch = |study| {
        service
            .retrieve(node, &what(study))
            .unwrap()
            .wait()
            .unwrap()
    };
    for study in [2, 3] {
        assert_eq!(fetch(study).end, RetrieveEnd::Complete);
    }
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows.iter().map(|r| r.image_count).sum::<u32>(), 4);
    let gone = fetch(9);
    assert_eq!(gone.end, RetrieveEnd::Failed(Reason::NothingFound));

    // Somebody else who shows another certificate gets neither a question nor the password.
    let before = house.server.access(100).unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let other = create_certificate(elsewhere.path(), &[]).unwrap();
    stop(&house);
    house.start(|s| s.tls = Some(other));
    assert_eq!(test(&config), Err(Reason::CertificateRefused));
    let (_, end) = search(&service, node, "");
    assert_eq!(end, QueryEnd::Failed(Reason::CertificateRefused));
    assert_eq!(house.server.access(100).unwrap(), before);

    // An account that may only look, and a wrong password.
    stop(&house);
    house.start(|s| s.tls = Some(tls));
    let with = |user: &str, password: &str| {
        let mut config = config.clone();
        let web = config.web.as_mut().unwrap();
        (web.user, web.password) = (user.into(), Secret::new(password).unwrap());
        config.name = user.into();
        config
    };
    let wrong = with("friend", "something else entirely");
    assert_eq!(test(&wrong), Err(Reason::Login));
    // It finds the studies of its album, and no more, and gets no file of them.
    let ward = with("ward", PASSWORD);
    assert_eq!(test(&ward), Ok(()));
    let ward = service.add_node(&ward).unwrap();
    let (uids, end) = search(&service, ward, "");
    assert_eq!((uids, end), (vec![study_uid(2)], QueryEnd::Complete));
    let refused = service.retrieve(ward, &what(2)).unwrap().wait().unwrap();
    assert_eq!(refused.end, RetrieveEnd::Failed(Reason::Login));
    assert_eq!(refused.counts.received, 0);
    assert!(service.shutdown());
}

/// Until it is off, a server on the same port still shows the certificate from before.
fn stop(house: &House) {
    let mut settings = house.server.settings();
    settings.enabled = false;
    house.server.set_settings(&settings).unwrap();
    wait_for("the end", || house.server.state() == WebState::Off);
}

#[test]
fn announcing() {
    let mut house = House::new();
    assert_eq!(house.server.settings(), {
        WebSettings {
            enabled: true,
            port: house.port,
            ..WebSettings::default()
        }
    });
    assert_eq!(house.server.announced(), Announced::No);
    let mut settings = house.server.settings();
    settings.announce = true;
    // Nobody could check who it is.
    assert!(house.server.set_settings(&settings).is_err());

    let folder = tempfile::tempdir().unwrap();
    let tls = create_certificate(folder.path(), &[]).unwrap();
    for name in ["x".repeat(64), "a\nb".into()] {
        settings.shown_as = name;
        settings.tls = Some(tls.clone());
        assert!(house.server.set_settings(&settings).is_err());
    }
    // This computer alone is told, as nobody else can connect.
    house.start(|s| (s.announce, s.tls) = (true, Some(tls)));
    let told = || house.server.announced() != Announced::No;
    wait_for("announcement", told);
    let name = house.server.settings().shown_as;
    assert!(name.starts_with("Viewer ") && name.len() == 15, "{name}");
    if house.server.announced() == Announced::Failed {
        // A computer without multicast on its own network, or whose port is taken.
        return;
    }
    let find = || {
        let (own, time) = ([std::net::Ipv4Addr::LOCALHOST], Duration::from_secs(1));
        viewer_nearby::find(&own, time, &AtomicBool::new(false)).unwrap()
    };
    let found = find();
    let ours = found.iter().find(|f| f.name == name);
    assert_eq!(ours.unwrap().address.port(), house.port);
    // It ends with the server.
    house.start(|s| s.announce = false);
    wait_for("end", || house.server.announced() == Announced::No);
    assert!(find().iter().all(|f| f.name != name));
}
