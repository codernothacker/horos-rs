//! TLS between two of our services, with certificates made here.

use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// Certificates for 127.0.0.1, as files.
pub fn certificates(dir: &Path) -> (PathBuf, TlsIdentity) {
    use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType};
    use rcgen::{IsCa, Issuer, KeyPair};
    let named = |name: &str| {
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, name);
        dn
    };
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.distinguished_name = named("Test CA");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::from_params(&params, &ca_key);
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap();
    params.distinguished_name = named("Test node");
    let cert = params.signed_by(&key, &issuer).unwrap();
    let save = |name: &str, pem: String| {
        let path = dir.join(name);
        std::fs::write(&path, pem).unwrap();
        path
    };
    let identity = TlsIdentity {
        certificate: save("cert.pem", cert.pem()),
        key: save("key.pem", key.serialize_pem()),
    };
    (save("ca.pem", ca.pem()), identity)
}

pub fn tls_listener(side: &Side, identity: TlsIdentity, client_roots: Option<PathBuf>) -> u16 {
    let mut settings = side.service.settings();
    settings.listener.tls = Some(ListenerTls {
        identity,
        client_roots,
    });
    side.service.set_settings(&settings).unwrap();
    side.listen("OURS")
}

/// Two of our services over TLS, with and without the right certificates.
#[test]
fn our_services_over_tls() {
    let (a, b, dir) = (Side::new(), Side::new(), tempfile::tempdir().unwrap());
    let (ca, identity) = certificates(dir.path());
    let port = tls_listener(&b, identity.clone(), Some(ca.clone()));
    let study = a.import(&write_study(dir.path(), 1, 3));
    a.quick_retries(2);
    let mut config = NodeConfig::new("b", "127.0.0.1", port, "OURS");
    config.tls = Some(NodeTls {
        roots: Some(ca.clone()),
        identity: Some(identity),
        server_name: None,
    });
    let node = a.service.add_node(&config).unwrap();
    let send = || {
        let job = a.service.send_study(study, node, Schedule::Now).unwrap();
        a.finished(job)
    };
    assert!(send().counts.is_complete());
    assert_eq!(b.image_count(), 3);

    let changed = |port: u16, change: &dyn Fn(&mut NodeTls)| {
        let mut config = config.clone();
        config.port = port;
        change(config.tls.as_mut().unwrap());
        a.service.update_node(node, &config).unwrap();
        let job = send();
        assert_eq!(job.counts.failed, 3);
        job.problem.unwrap()
    };
    let without = |change: &dyn Fn(&mut NodeTls)| changed(port, change);
    let missing = without(&|tls| tls.roots = Some("missing.pem".into()));
    assert_eq!(missing, Reason::TlsFiles);
    let other = tempfile::tempdir().unwrap();
    let (other_ca, _) = certificates(other.path());
    let untrusted = without(&|tls| tls.roots = Some(other_ca.clone()));
    assert_eq!(untrusted, Reason::CertificateRefused);
    let anonymous = without(&|tls| tls.identity = None);
    assert_eq!(anonymous, Reason::TlsRefused);

    // A node that does not tell the reason.
    let (port, connections) = closing_node(config.tls.as_ref().unwrap());
    let closed = changed(port, &|_| {});
    assert_eq!(closed, Reason::TlsClosed);
    // It was tried again.
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

/// Closes each connection after the handshake without telling why, as when the
/// alert is lost. Counts them. A real reset is tested in `viewer-net`.
fn closing_node(tls: &NodeTls) -> (u16, Arc<AtomicU32>) {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let identity = tls.identity.as_ref().unwrap();
    let certificate = CertificateDer::from_pem_file(&identity.certificate).unwrap();
    let key = PrivateKeyDer::from_pem_file(&identity.key).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connections = Arc::new(AtomicU32::new(0));
    let count = connections.clone();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let mut tcp = tcp.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            let mut session = rustls::ServerConnection::new(config.clone()).unwrap();
            while session.is_handshaking() {
                session.complete_io(&mut tcp).unwrap();
            }
            // A part of the association request, then no answer and no alert.
            let mut stream = rustls::Stream::new(&mut session, &mut tcp);
            stream.read_exact(&mut [0]).unwrap();
        }
    });
    (port, connections)
}
