//! With a certificate of our own.

use super::*;
use rustls::pki_types::ServerName;
use rustls::pki_types::pem::PemObject;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::sync::Arc;

fn client(house: &House, tls: &WebTls, name: &str, request: &str) -> Result<Reply, String> {
    let mut roots = RootCertStore::empty();
    let own = rustls::pki_types::CertificateDer::from_pem_file(&tls.certificate).unwrap();
    roots.add(own).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(name.to_owned()).unwrap();
    let connection = ClientConnection::new(Arc::new(config), name).unwrap();
    let mut stream = StreamOwned::new(connection, connect(house.port));
    stream
        .write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    Reply::read(&out).ok_or_else(|| "no answer".into())
}

#[test]
fn over_tls_with_a_certificate_of_our_own() {
    let mut house = House::new();
    let names = vec!["viewer.example".to_owned()];
    let folder = tempfile::tempdir().unwrap();
    let tls = create_certificate(folder.path(), &names).unwrap();
    // On loopback only, so that no test opens a port to others.
    house.start(|s| {
        s.port = free_port();
        s.tls = Some(tls.clone());
        s.names = names;
    });
    let print = fingerprint(&tls.certificate).unwrap();
    let WebState::Running {
        fingerprint: shown, ..
    } = house.server.state()
    else {
        panic!()
    };
    assert_eq!(shown, Some(print));

    let port = house.port;
    let body = log_in_body("all", PASSWORD);
    let request = |host: &str| {
        format!(
            "POST /api/login HTTP/1.1\r\nHost: {host}:{port}\r\nOrigin: https://{host}:{port}\r\n\
             Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    for host in ["127.0.0.1", "localhost", "viewer.example"] {
        let reply = client(&house, &tls, host, &request(host)).unwrap();
        assert_eq!(reply.status, 200, "{host}");
        let cookie = reply.header("set-cookie").unwrap();
        assert!(cookie.starts_with("__Host-viewer="));
        assert!(reply.header("strict-transport-security").is_some());
    }
    // A name that the certificate does not have, and one that the server does not have.
    assert!(client(&house, &tls, "other.example", &request("127.0.0.1")).is_err());
    let foreign = client(&house, &tls, "localhost", &request("other.example"));
    assert_eq!(foreign.unwrap().status, 421);
    // Without TLS nobody gets an answer.
    let plain = request("127.0.0.1").replace("https:", "http:");
    assert!(raw(port, &plain).is_none());
}
