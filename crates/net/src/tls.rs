//! TLS configuration, TLS 1.2 and later only.
//!
//! Peer certificates are always verified by the client. There is deliberately
//! no way to turn that off here; a self-signed peer is handled by trusting its
//! certificate explicitly with [`TlsClient::from_pem_roots`].

use crate::error::{Error, Result, TimeoutKind};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig, SupportedProtocolVersion};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

static VERSIONS: &[&SupportedProtocolVersion] = &[&rustls::version::TLS13, &rustls::version::TLS12];

/// Limits for reading what a refused client still sends.
const LINGER_TIME: Duration = Duration::from_secs(2);
const LINGER_BYTES: u64 = 64 * 1024;

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

fn parse_certs(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>> {
    let certs: Vec<_> = CertificateDer::pem_slice_iter(pem)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| Error::InvalidArgument("malformed PEM certificate"))?;
    if certs.is_empty() {
        return Err(Error::InvalidArgument("no certificate found in PEM"));
    }
    Ok(certs)
}

fn parse_key(pem: &[u8]) -> Result<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_slice(pem)
        .map_err(|_| Error::InvalidArgument("malformed PEM private key"))
}

fn root_store(pem: &[u8]) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for cert in parse_certs(pem)? {
        roots.add(cert).map_err(Error::Tls)?;
    }
    Ok(roots)
}

/// TLS settings for outgoing associations.
#[derive(Clone)]
pub struct TlsClient {
    roots: Arc<RootCertStore>,
    config: Arc<ClientConfig>,
    server_name: Option<String>,
}

impl std::fmt::Debug for TlsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsClient")
            .field("server_name", &self.server_name)
            .finish_non_exhaustive()
    }
}

impl TlsClient {
    /// Trust only the certificates in `pem`.
    pub fn from_pem_roots(pem: &[u8]) -> Result<Self> {
        Self::with_roots(root_store(pem)?)
    }

    /// Trust the certificates of the operating system store.
    pub fn from_system_roots() -> Result<Self> {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        if roots.is_empty() {
            return Err(Error::InvalidArgument("no usable system root certificate"));
        }
        Self::with_roots(roots)
    }

    fn with_roots(roots: RootCertStore) -> Result<Self> {
        let roots = Arc::new(roots);
        let config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(VERSIONS)
            .map_err(Error::Tls)?
            .with_root_certificates(roots.clone())
            .with_no_client_auth();
        Ok(Self {
            roots,
            config: Arc::new(config),
            server_name: None,
        })
    }

    /// Present a client certificate (mutual TLS).
    pub fn with_identity(mut self, cert_chain_pem: &[u8], key_pem: &[u8]) -> Result<Self> {
        let config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(VERSIONS)
            .map_err(Error::Tls)?
            .with_root_certificates(self.roots.clone())
            .with_client_auth_cert(parse_certs(cert_chain_pem)?, parse_key(key_pem)?)
            .map_err(Error::Tls)?;
        self.config = Arc::new(config);
        Ok(self)
    }

    /// Name the server certificate must be valid for, when it differs from
    /// the host used to connect. The name is still verified.
    pub fn with_server_name(mut self, name: impl Into<String>) -> Self {
        self.server_name = Some(name.into());
        self
    }

    pub(crate) async fn connect(
        &self,
        host: &str,
        tcp: TcpStream,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let name = self.server_name.as_deref().unwrap_or(host).to_owned();
        let name = ServerName::try_from(name)
            .map_err(|_| Error::InvalidArgument("invalid TLS server name"))?;
        tokio_rustls::TlsConnector::from(self.config.clone())
            .connect(name, tcp)
            .await
            .map_err(|e| Error::from_io(e).after_tls())
    }
}

/// Whether a TLS server authenticates its clients by certificate.
#[derive(Clone, Copy, Debug)]
pub enum ClientAuth<'a> {
    /// Require a client certificate issued by one of these PEM roots.
    Required { roots_pem: &'a [u8] },
    /// Encrypt, but accept clients without a certificate.
    NotRequired,
}

/// TLS settings for incoming associations.
#[derive(Clone)]
pub struct TlsServer {
    config: Arc<ServerConfig>,
}

impl std::fmt::Debug for TlsServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsServer").finish_non_exhaustive()
    }
}

impl TlsServer {
    pub fn from_pem(cert_chain_pem: &[u8], key_pem: &[u8], auth: ClientAuth<'_>) -> Result<Self> {
        let builder = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(VERSIONS)
            .map_err(Error::Tls)?;
        let builder = match auth {
            ClientAuth::Required { roots_pem } => {
                let verifier = WebPkiClientVerifier::builder_with_provider(
                    Arc::new(root_store(roots_pem)?),
                    provider(),
                )
                .build()
                .map_err(|_| Error::InvalidArgument("unusable client root certificates"))?;
                builder.with_client_cert_verifier(verifier)
            }
            ClientAuth::NotRequired => builder.with_no_client_auth(),
        };
        let config = builder
            .with_single_cert(parse_certs(cert_chain_pem)?, parse_key(key_pem)?)
            .map_err(Error::Tls)?;
        Ok(Self {
            config: Arc::new(config),
        })
    }

    /// The handshake of a connection that came in, within `limit`.
    pub async fn accept(
        &self,
        tcp: TcpStream,
        limit: Duration,
    ) -> Result<tokio_rustls::server::TlsStream<TcpStream>> {
        let handshake = tokio_rustls::TlsAcceptor::from(self.config.clone())
            .accept(tcp)
            .into_fallible();
        match tokio::time::timeout(limit, handshake).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err((e, tcp))) => {
                linger(tcp).await;
                Err(Error::from_io(e))
            }
            Err(_) => Err(Error::Timeout(TimeoutKind::Connect)),
        }
    }
}

/// Close after a failed handshake. rustls has written the alert already. When
/// a socket is closed with data that was not read, such as the association
/// request, the system resets the connection, and Windows then takes the alert
/// away from the client. So wait for the client to close, but not long.
async fn linger(mut tcp: TcpStream) {
    let wait = async {
        tcp.shutdown().await?;
        let mut rest = (&mut tcp).take(LINGER_BYTES);
        tokio::io::copy(&mut rest, &mut tokio::io::sink()).await
    };
    let _ = tokio::time::timeout(LINGER_TIME, wait).await;
}
