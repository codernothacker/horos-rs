//! TLS between two of our services, with certificates made here.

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

    let without = |change: &dyn Fn(&mut NodeTls)| {
        let mut config = config.clone();
        change(config.tls.as_mut().unwrap());
        a.service.update_node(node, &config).unwrap();
        let job = send();
        assert_eq!(job.counts.failed, 3);
        job.problem.unwrap()
    };
    let missing = without(&|tls| tls.roots = Some("missing.pem".into()));
    assert_eq!(missing, Reason::TlsFiles);
    let other = tempfile::tempdir().unwrap();
    let (other_ca, _) = certificates(other.path());
    let untrusted = without(&|tls| tls.roots = Some(other_ca.clone()));
    assert_eq!(untrusted, Reason::CertificateRefused);
    let anonymous = without(&|tls| tls.identity = None);
    assert_eq!(anonymous, Reason::TlsRefused);
}
