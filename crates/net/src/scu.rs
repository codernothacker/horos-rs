//! SCU side: connecting, associating and C-ECHO.

use crate::assoc::{self, Association, Ctl, Io, Limits, Proposal};
use crate::command::{Command, field};
use crate::error::{Error, Result, TimeoutKind};
use crate::status::Status;
use crate::tls::TlsClient;
use crate::uid;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

/// A remote DICOM node.
#[derive(Clone, Debug)]
pub struct RemoteNode {
    /// Host name or IP address.
    pub host: String,
    pub port: u16,
    pub ae_title: String,
    /// `None` for an unencrypted connection.
    pub tls: Option<TlsClient>,
}

impl RemoteNode {
    /// A node without TLS.
    pub fn new(host: impl Into<String>, port: u16, ae_title: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            ae_title: ae_title.into(),
            tls: None,
        }
    }

    pub fn with_tls(mut self, tls: TlsClient) -> Self {
        self.tls = Some(tls);
        self
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// TCP connection and TLS handshake.
    pub connect: Duration,
    /// Answer to the association request.
    pub association: Duration,
    /// Each response, and each PDU of a data set.
    pub response: Duration,
    /// All answers to a query. A peer that goes on for longer is left.
    pub query: Duration,
    /// Acceptance of each PDU by the peer.
    pub write: Duration,
    /// Time for the peer to confirm a C-CANCEL before the association is
    /// aborted.
    pub cancel_grace: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            association: Duration::from_secs(30),
            response: Duration::from_secs(120),
            query: Duration::from_secs(900),
            write: Duration::from_secs(30),
            cancel_grace: Duration::from_secs(5),
        }
    }
}

/// How objects are encoded on the network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SendAs {
    /// As the file has it. When the peer does not take that, without compression.
    #[default]
    Stored,
    /// With one of [`uid::UNCOMPRESSED`], whatever else the peer would take. Videos stay as
    /// they are, because nothing could be made of them.
    Uncompressed(String),
    /// What is not compressed yet, with this compressed transfer syntax if the peer takes it and
    /// the [`Transcoder`](crate::Transcoder) can. All other files as with [`Self::Stored`].
    Compressed(String),
}

/// Settings of the local node for outgoing associations.
#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub ae_title: String,
    pub timeouts: Timeouts,
    /// Largest P-DATA PDU accepted, clamped to 4 KiB ..= 1 MiB.
    pub max_pdu: u32,
    pub send_as: SendAs,
    /// Specific Character Set of searches with other letters than ASCII, if it has all of them.
    /// Matches that do not name theirs are read with it. `None` asks in UTF-8.
    pub character_set: Option<String>,
}

impl ClientConfig {
    pub fn new(ae_title: impl Into<String>) -> Self {
        Self {
            ae_title: ae_title.into(),
            timeouts: Timeouts::default(),
            max_pdu: assoc::DEFAULT_PDU,
            send_as: SendAs::default(),
            character_set: None,
        }
    }
}

/// SCU for one remote node. Every operation uses its own association, which
/// is released on success and aborted on failure or cancellation.
#[derive(Clone, Debug)]
pub struct DicomClient {
    pub(crate) config: ClientConfig,
    pub(crate) remote: RemoteNode,
}

impl DicomClient {
    pub fn new(config: ClientConfig, remote: RemoteNode) -> Self {
        Self { config, remote }
    }

    async fn connect(&self) -> Result<(Box<dyn Io>, Option<SocketAddr>)> {
        let connect = async {
            let tcp = TcpStream::connect((self.remote.host.as_str(), self.remote.port))
                .await
                .map_err(Error::Connect)?;
            let _ = tcp.set_nodelay(true);
            let address = tcp.peer_addr().ok();
            let io = match &self.remote.tls {
                None => Box::new(tcp) as Box<dyn Io>,
                Some(tls) => Box::new(tls.connect(&self.remote.host, tcp).await?),
            };
            Ok((io, address))
        };
        tokio::time::timeout(self.config.timeouts.connect, connect)
            .await
            .map_err(|_| Error::Timeout(TimeoutKind::Connect))?
    }

    pub(crate) async fn associate(
        &self,
        contexts: Vec<(String, Vec<String>)>,
        scp_roles: Vec<String>,
        cancel: &CancellationToken,
    ) -> Result<Association> {
        let (io, address) = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Error::Cancelled),
            io = self.connect() => io?,
        };
        let proposal = Proposal {
            calling_ae: self.config.ae_title.clone(),
            called_ae: self.remote.ae_title.clone(),
            contexts,
            scp_roles,
        };
        let limits = Limits {
            max_pdu: self.config.max_pdu,
            association: self.config.timeouts.association,
            read: self.config.timeouts.response,
            write: self.config.timeouts.write,
        };
        let result = Association::request(io, address, proposal, limits, cancel).await;
        match &self.remote.tls {
            // The answer is the first PDU, so nothing was received.
            Some(_) => result.map_err(Error::after_tls),
            None => result,
        }
    }

    /// C-ECHO.
    pub async fn echo(&self, cancel: &CancellationToken) -> Result<Status> {
        let contexts = vec![uncompressed_context(uid::VERIFICATION)];
        let mut assoc = self.associate(contexts, Vec::new(), cancel).await?;
        let result = async {
            let context = assoc.context_for(uid::VERIFICATION)?.id;
            let request = Command::request(field::C_ECHO_RQ, 1, uid::VERIFICATION);
            assoc.send_command(context, &request).await?;
            let mut ctl = Ctl::abort_on(cancel);
            assoc
                .recv_response(&mut ctl, field::C_ECHO_RQ, 1)
                .await?
                .status()
        }
        .await;
        finish(assoc, result).await
    }
}

pub(crate) fn uncompressed_context(abstract_syntax: &str) -> (String, Vec<String>) {
    (
        abstract_syntax.to_owned(),
        uid::UNCOMPRESSED.iter().map(|&t| t.to_owned()).collect(),
    )
}

/// Release the association after success, abort it after an error.
pub(crate) async fn finish<T>(assoc: Association, result: Result<T>) -> Result<T> {
    match &result {
        Ok(_) | Err(Error::NoAcceptedContext | Error::RoleNotAccepted) => assoc.release().await,
        Err(_) => assoc.abort().await,
    }
    result
}
