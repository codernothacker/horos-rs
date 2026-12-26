use std::io::{Read, Write};
use std::net::TcpStream;

use super::*;

#[test]
fn listener_is_off_at_first_and_follows_the_settings() {
    let side = Side::new();
    let settings = side.service.settings();
    assert!(!settings.listener.enabled);
    assert!(settings.listener.address.is_loopback());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(side.service.listener_state(), ListenerState::Off);

    let first = side.listen("OURS");
    assert!(TcpStream::connect(("127.0.0.1", first)).is_ok());
    // It is on again after a restart, on the same port.
    let side = side.restart();
    assert_eq!(side.wait_listening(), first);

    let mut settings = side.service.settings();
    settings.listener.port = free_port();
    side.service.set_settings(&settings).unwrap();
    wait_for("the new port", || {
        side.wait_listening() == settings.listener.port
    });
    assert!(TcpStream::connect(("127.0.0.1", first)).is_err());

    settings.listener.enabled = false;
    side.service.set_settings(&settings).unwrap();
    wait_for("the end", || {
        side.service.listener_state() == ListenerState::Off
    });
    assert!(TcpStream::connect(("127.0.0.1", settings.listener.port)).is_err());
}

#[test]
fn a_port_in_use_is_reported() {
    let side = Side::new();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut settings = side.service.settings();
    settings.listener.enabled = true;
    settings.listener.port = taken.local_addr().unwrap().port();
    side.service.set_settings(&settings).unwrap();
    wait_for("the failure", || {
        side.service.listener_state() == ListenerState::Failed(Reason::CannotListen)
    });
}

/// Only the rule is tested: a test must not open a port to the network.
#[test]
fn open_listeners_are_exposed_without_names_or_tls() {
    let mut listener = ListenerSettings {
        enabled: true,
        ..ListenerSettings::default()
    };
    assert!(!listener.is_exposed());
    listener.address = "0.0.0.0".parse().unwrap();
    assert!(listener.is_exposed());
    listener.allowed_callers = Some(vec!["CT1".into()]);
    assert!(!listener.is_exposed());
    listener.allowed_callers = None;
    let file = PathBuf::from("x.pem");
    listener.tls = Some(ListenerTls {
        identity: TlsIdentity {
            certificate: file.clone(),
            key: file,
        },
        client_roots: None,
    });
    assert!(!listener.is_exposed());
}

#[test]
fn only_allowed_callers_get_in() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let mut settings = side.service.settings();
    settings.listener.allowed_callers = Some(vec!["FRIEND".into()]);
    side.service.set_settings(&settings).unwrap();
    let port = side.listen("OURS");
    let paths = write_study(dir.path(), 1, 1);
    let token = CancellationToken::new();
    let stranger = client(port, "STRANGER");
    let refused = runtime().block_on(stranger.store(&paths, None, |_| {}, &token));
    assert!(matches!(refused, Err(viewer_net::Error::Rejected(_))));
    assert_eq!(statuses(&store(port, "FRIEND", &paths)), [0]);
}

#[test]
fn garbage_does_not_stop_the_listener() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let mut state = 0x9E37_79B9u32;
    for n in 0..40usize {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // At once: macOS refuses it when the peer has closed the connection.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut bytes: Vec<u8> = (0..n * 13)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        if n % 2 == 0 && !bytes.is_empty() {
            // Looks like an association request, with any length.
            bytes[0] = 1;
        }
        let _ = stream.write_all(&bytes);
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let _ = stream.read_to_end(&mut Vec::new());
    }
    let paths = write_study(dir.path(), 1, 1);
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0]);
}

#[test]
fn values_are_checked_when_saved() {
    let service = Side::new().service;
    let good = NodeConfig::new("PACS", "pacs.example", 104, "ARCHIVE");
    let bad = |change: fn(&mut NodeConfig)| {
        let mut node = good.clone();
        change(&mut node);
        assert!(matches!(service.add_node(&node), Err(Error::Invalid(_))));
    };
    bad(|n| n.ae_title = "SEVENTEEN_LETTERS".into());
    bad(|n| n.ae_title = " ".into());
    bad(|n| n.ae_title = "A\\B".into());
    bad(|n| n.ae_title = "KÖLN".into());
    bad(|n| n.port = 0);
    bad(|n| n.host = "two words".into());
    bad(|n| n.name = String::new());

    let id = service.add_node(&good).unwrap();
    assert!(matches!(service.add_node(&good), Err(Error::Invalid(_))));
    let mut changed = good.clone();
    changed.retrieve = RetrieveMethod::Move;
    changed.tls = Some(NodeTls {
        roots: Some("C:\\certs\\ca.pem".into()),
        identity: None,
        server_name: Some("pacs".into()),
    });
    service.update_node(id, &changed).unwrap();
    assert_eq!(service.nodes().unwrap()[0].config, changed);

    let mut settings = service.settings();
    settings.ae_title = String::new();
    assert!(service.set_settings(&settings).is_err());
    let mut settings = service.settings();
    settings.listener.port = 0;
    assert!(service.set_settings(&settings).is_err());
    assert_eq!(service.settings(), Settings::default());
}

#[test]
fn a_node_can_be_tested() {
    let side = Side::new();
    let sink = Sink::with(
        free_port(),
        Duration::ZERO,
        Some(vec!["KNOWN".into()]),
        |_| Status::SUCCESS,
    );
    let test = |port| {
        let node = NodeConfig::new("node", "127.0.0.1", port, "SINK");
        side.service.test_node(&node).unwrap().recv().unwrap()
    };
    assert_eq!(test(sink.port), Err(Reason::CallingAeRefused));
    let mut settings = side.service.settings();
    settings.ae_title = "KNOWN".into();
    side.service.set_settings(&settings).unwrap();
    assert_eq!(test(sink.port), Ok(()));
    assert_eq!(test(free_port()), Err(Reason::CannotConnect));
    assert_eq!(side.activity(ActivityKind::Test).len(), 3);
}

#[test]
fn shutdown_does_not_wait_for_silent_peers() {
    let side = Side::new();
    let port = side.listen("OURS");
    let _idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let node = side.node("silent", port, "SILENT");
    let _query = side.service.query(&[node], &StudySearch::default());
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    side.close();
    assert!(start.elapsed() < PacsService::SHUTDOWN_LIMIT);
}
