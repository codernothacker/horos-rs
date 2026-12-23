//! TLS on loopback with certificates generated here.

mod common;

use common::*;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use viewer_net::*;

struct Ca(CertifiedIssuer<'static, KeyPair>);

impl Ca {
    fn new() -> Self {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        Self(CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap())
    }

    fn pem(&self) -> String {
        self.0.pem()
    }

    /// Certificate and key for a host.
    fn issue(&self, name: &str) -> (String, String) {
        let key = KeyPair::generate().unwrap();
        let params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        let cert = params.signed_by(&key, &self.0).unwrap();
        (cert.pem(), key.serialize_pem())
    }
}

async fn serve(tls: TlsServer) -> (ScpServer, std::sync::Arc<Recorder>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.tls = Some(tls);
    let recorder = Recorder::new();
    let server = ScpServer::bind(config, recorder.clone()).await.unwrap();
    (server, recorder, dir)
}

fn tls_client(server: &ScpServer, tls: TlsClient) -> DicomClient {
    let port = server.local_addr().port();
    client_with(RemoteNode::new("127.0.0.1", port, "TEST-SCP").with_tls(tls))
}

#[tokio::test]
async fn trusted_certificate() {
    let ca = Ca::new();
    let (cert, key) = ca.issue("127.0.0.1");
    let tls =
        TlsServer::from_pem(cert.as_bytes(), key.as_bytes(), ClientAuth::NotRequired).unwrap();
    let (server, recorder, _dir) = serve(tls).await;
    let trust = TlsClient::from_pem_roots(ca.pem().as_bytes()).unwrap();
    let client = tls_client(&server, trust);
    assert_eq!(client.echo(&token()).await.unwrap(), Status::SUCCESS);

    let source = tempfile::tempdir().unwrap();
    let path = write_file(source.path(), CT, 1, ELE, 512);
    let report = client
        .store(std::slice::from_ref(&path), None, |_| {}, &token())
        .await
        .unwrap();
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(dataset_bytes(&recorder.path_of(1)), dataset_bytes(&path));

    // The server does not fall back to plain text.
    let plain = common::client(server.local_addr());
    assert!(plain.echo(&token()).await.is_err());
    server.shutdown().await;
}

fn is_certificate_error(result: Result<Status>) -> bool {
    matches!(
        result,
        Err(Error::Tls(rustls::Error::InvalidCertificate(_)))
    )
}

#[tokio::test]
async fn untrusted_or_misnamed_certificate_is_rejected() {
    let ca = Ca::new();
    let (cert, key) = ca.issue("pacs.example");
    let tls =
        TlsServer::from_pem(cert.as_bytes(), key.as_bytes(), ClientAuth::NotRequired).unwrap();
    let (server, _, _dir) = serve(tls).await;
    let trusted = TlsClient::from_pem_roots(ca.pem().as_bytes()).unwrap();
    let other = TlsClient::from_pem_roots(Ca::new().pem().as_bytes())
        .unwrap()
        .with_server_name("pacs.example");

    let result = tls_client(&server, other).echo(&token()).await;
    assert!(is_certificate_error(result));
    // Issued by a trusted CA, but for another host.
    let result = tls_client(&server, trusted.clone()).echo(&token()).await;
    assert!(is_certificate_error(result));
    let named = trusted.with_server_name("pacs.example");
    tls_client(&server, named).echo(&token()).await.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn client_certificates_can_be_required() {
    let ca = Ca::new();
    let ca_pem = ca.pem();
    let (cert, key) = ca.issue("127.0.0.1");
    let auth = ClientAuth::Required {
        roots_pem: ca_pem.as_bytes(),
    };
    let tls = TlsServer::from_pem(cert.as_bytes(), key.as_bytes(), auth).unwrap();
    let (server, _, _dir) = serve(tls).await;
    let trust = TlsClient::from_pem_roots(ca_pem.as_bytes()).unwrap();

    assert!(
        tls_client(&server, trust.clone())
            .echo(&token())
            .await
            .is_err()
    );
    let (cert, key) = Ca::new().issue("client");
    let foreign = trust
        .clone()
        .with_identity(cert.as_bytes(), key.as_bytes())
        .unwrap();
    assert!(tls_client(&server, foreign).echo(&token()).await.is_err());
    let (cert, key) = ca.issue("client");
    let known = trust
        .with_identity(cert.as_bytes(), key.as_bytes())
        .unwrap();
    tls_client(&server, known).echo(&token()).await.unwrap();
    server.shutdown().await;
}
