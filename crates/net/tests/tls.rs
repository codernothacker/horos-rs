//! TLS on loopback with certificates generated here.

mod common;

use common::*;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair};
use rustls::AlertDescription;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use viewer_net::*;

struct Ca(CertifiedIssuer<'static, KeyPair>);

impl Ca {
    fn new() -> Self {
        Self::named("Test CA")
    }

    fn named(name: &str) -> Self {
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.distinguished_name.push(DnType::CommonName, name);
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

async fn serve(tls: TlsServer) -> (ScpServer, Arc<Recorder>, tempfile::TempDir) {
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

    let alert = |result: Result<Status>| match result {
        Err(Error::Tls(rustls::Error::AlertReceived(alert))) => alert,
        other => panic!("{other:?}"),
    };
    // The server tells the reason, although the client was done before it.
    let anonymous = tls_client(&server, trust.clone());
    for _ in 0..20 {
        let refused = alert(anonymous.echo(&token()).await);
        assert_eq!(refused, AlertDescription::CertificateRequired);
    }
    let (cert, key) = Ca::named("Another CA").issue("client");
    let foreign = trust
        .clone()
        .with_identity(cert.as_bytes(), key.as_bytes())
        .unwrap();
    let refused = alert(tls_client(&server, foreign).echo(&token()).await);
    assert_eq!(refused, AlertDescription::UnknownCA);
    let (cert, key) = ca.issue("client");
    let known = trust
        .with_identity(cert.as_bytes(), key.as_bytes())
        .unwrap();
    tls_client(&server, known).echo(&token()).await.unwrap();
    server.shutdown().await;
}

/// Other servers close with unread data, which resets the connection.
#[tokio::test]
async fn reset_after_the_handshake_has_its_own_error() {
    let ca = Ca::new();
    let (cert, key) = ca.issue("127.0.0.1");
    let certs = CertificateDer::pem_slice_iter(cert.as_bytes())
        .collect::<Result<_, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    for version in [&rustls::version::TLS13, &rustls::version::TLS12] {
        let config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(Vec::clone(&certs), key.clone_key())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut stream = acceptor.accept(tcp).await.unwrap();
            // Now the client waits for the answer to its request.
            stream.read_u8().await.unwrap();
            stream.get_ref().0.set_zero_linger().unwrap();
            drop(stream);
            // Without TLS it is a lost connection as before.
            let (tcp, _) = listener.accept().await.unwrap();
            tcp.readable().await.unwrap();
            tcp.set_zero_linger().unwrap();
        });
        let node = RemoteNode::new("127.0.0.1", port, "PEER");
        let trust = TlsClient::from_pem_roots(ca.pem().as_bytes()).unwrap();
        let result = client_with(node.clone().with_tls(trust))
            .echo(&token())
            .await;
        assert!(matches!(result, Err(Error::TlsClosed)), "{result:?}");
        let result = client_with(node).echo(&token()).await;
        assert!(matches!(result, Err(Error::ConnectionClosed)), "{result:?}");
        server.await.unwrap();
    }
}

/// A client whose handshake failed can keep its place, but not for long.
#[tokio::test]
async fn refused_clients_are_closed_and_counted() {
    let ca = Ca::new();
    let (cert, key) = ca.issue("127.0.0.1");
    let tls =
        TlsServer::from_pem(cert.as_bytes(), key.as_bytes(), ClientAuth::NotRequired).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.tls = Some(tls);
    config.max_associations = 1;
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let trust = TlsClient::from_pem_roots(ca.pem().as_bytes()).unwrap();
    let good = tls_client(&server, trust);

    // Not TLS, and it does not close.
    let mut silent = TcpStream::connect(server.local_addr()).await.unwrap();
    silent.write_all(&[7; 100]).await.unwrap();
    let start = Instant::now();
    let mut alert = Vec::new();
    silent.read_to_end(&mut alert).await.unwrap();
    assert!(!alert.is_empty());
    let busy = good.echo(&token()).await;
    let full = Error::Rejected(Rejection::LocalLimitExceeded);
    assert_eq!(format!("{busy:?}"), format!("{:?}", Err::<Status, _>(full)));
    while good.echo(&token()).await.is_err() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(start.elapsed() > Duration::from_secs(1));

    // One that sends without an end is closed much sooner.
    let mut endless = TcpStream::connect(server.local_addr()).await.unwrap();
    let start = Instant::now();
    let chunk = vec![7; 32 * 1024];
    while endless.write_all(&chunk).await.is_ok() {
        assert!(start.elapsed() < Duration::from_millis(1500));
    }
    server.shutdown().await;
}
