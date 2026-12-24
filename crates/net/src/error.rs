//! Error types. None of them carries data set content or credentials.

use dicom_ul::pdu::{
    AbortRQSource, AssociationRJ, AssociationRJResult, AssociationRJServiceProviderASCEReason,
    AssociationRJServiceProviderPresentationReason, AssociationRJServiceUserReason,
    AssociationRJSource,
};
use std::io;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("could not connect: {0}")]
    Connect(#[source] io::Error),
    #[error("network error: {0}")]
    Network(#[source] io::Error),
    /// The TLS handshake or session failed. An untrusted, expired or
    /// mismatched peer certificate is `rustls::Error::InvalidCertificate`.
    #[error("TLS error: {0}")]
    Tls(#[source] rustls::Error),
    #[error("timed out: {0:?}")]
    Timeout(TimeoutKind),
    #[error("cancelled")]
    Cancelled,
    #[error("association rejected: {0:?}")]
    Rejected(Rejection),
    #[error("association aborted by the peer: {0:?}")]
    PeerAborted(AbortSource),
    #[error("connection closed by the peer")]
    ConnectionClosed,
    /// The connection ended during the TLS handshake, or after it and before
    /// the peer had sent a PDU. With TLS 1.3 the client is done first, so a
    /// server that refuses it may close the connection only then, and the
    /// reason can be lost.
    #[error(
        "the connection ended after the TLS handshake; the peer may refuse the secure \
         connection or require a certificate"
    )]
    TlsClosed,
    #[error("protocol violation: {0:?}")]
    Protocol(ProtocolError),
    /// The peer accepted the association but none of the needed contexts.
    #[error("no usable presentation context was accepted")]
    NoAcceptedContext,
    /// C-GET: the peer did not grant the SCP role for any storage class.
    #[error("the peer did not accept the SCP role for storage")]
    RoleNotAccepted,
    #[error("data set exceeds the configured size limit")]
    DatasetTooLarge,
    #[error("data set could not be encoded or decoded")]
    Dataset,
    /// Not a DICOM file, or its File Meta Information is damaged or larger
    /// than 64 MiB.
    #[error("the file has no usable DICOM file header")]
    FileHeader,
    #[error("storage error: {0}")]
    Storage(#[source] io::Error),
}

impl Error {
    /// Classify an error of a socket which may be wrapped in TLS.
    pub(crate) fn from_io(e: io::Error) -> Self {
        if let Some(tls) = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
            return Self::Tls(tls.clone());
        }
        match e.kind() {
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe => Self::ConnectionClosed,
            _ => Self::Network(e),
        }
    }

    /// The same when the connection uses TLS and the peer has sent no PDU.
    pub(crate) fn after_tls(self) -> Self {
        match self {
            Self::ConnectionClosed => Self::TlsClosed,
            other => other,
        }
    }
}

impl From<ProtocolError> for Error {
    fn from(e: ProtocolError) -> Self {
        Self::Protocol(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimeoutKind {
    /// TCP connection and TLS handshake.
    Connect,
    /// Association negotiation.
    Association,
    /// Waiting for the peer to send.
    Response,
    /// Waiting for the peer to read.
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProtocolError {
    PduTooLarge,
    MalformedPdu,
    UnexpectedPdu,
    UnsupportedProtocolVersion,
    MalformedCommand,
    UnexpectedCommand,
    UnexpectedMessageId,
    InvalidPresentationContext,
    PeerPduLimitTooSmall,
}

/// Who aborted the association.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortSource {
    ServiceUser,
    ServiceProvider,
    Unknown,
}

impl From<AbortRQSource> for AbortSource {
    fn from(s: AbortRQSource) -> Self {
        match s {
            AbortRQSource::ServiceUser => Self::ServiceUser,
            AbortRQSource::ServiceProvider(_) => Self::ServiceProvider,
            AbortRQSource::Reserved => Self::Unknown,
        }
    }
}

/// Reason given in an A-ASSOCIATE-RJ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Rejection {
    CallingAeNotRecognized,
    CalledAeNotRecognized,
    ApplicationContextNotSupported,
    ProtocolVersionNotSupported,
    TemporaryCongestion,
    LocalLimitExceeded,
    Other { transient: bool },
}

impl From<AssociationRJ> for Rejection {
    fn from(rj: AssociationRJ) -> Self {
        use AssociationRJServiceProviderPresentationReason as Presentation;
        use AssociationRJServiceUserReason as User;
        match rj.source {
            AssociationRJSource::ServiceUser(User::CallingAETitleNotRecognized) => {
                Self::CallingAeNotRecognized
            }
            AssociationRJSource::ServiceUser(User::CalledAETitleNotRecognized) => {
                Self::CalledAeNotRecognized
            }
            AssociationRJSource::ServiceUser(User::ApplicationContextNameNotSupported) => {
                Self::ApplicationContextNotSupported
            }
            AssociationRJSource::ServiceProviderASCE(
                AssociationRJServiceProviderASCEReason::ProtocolVersionNotSupported,
            ) => Self::ProtocolVersionNotSupported,
            AssociationRJSource::ServiceProviderPresentation(Presentation::TemporaryCongestion) => {
                Self::TemporaryCongestion
            }
            AssociationRJSource::ServiceProviderPresentation(Presentation::LocalLimitExceeded) => {
                Self::LocalLimitExceeded
            }
            _ => Self::Other {
                transient: rj.result == AssociationRJResult::Transient,
            },
        }
    }
}

impl From<Rejection> for AssociationRJ {
    fn from(r: Rejection) -> Self {
        use AssociationRJServiceProviderPresentationReason as Presentation;
        use AssociationRJServiceUserReason as User;
        let (transient, source) = match r {
            Rejection::CallingAeNotRecognized => (
                false,
                AssociationRJSource::ServiceUser(User::CallingAETitleNotRecognized),
            ),
            Rejection::CalledAeNotRecognized => (
                false,
                AssociationRJSource::ServiceUser(User::CalledAETitleNotRecognized),
            ),
            Rejection::ApplicationContextNotSupported => (
                false,
                AssociationRJSource::ServiceUser(User::ApplicationContextNameNotSupported),
            ),
            Rejection::ProtocolVersionNotSupported => (
                false,
                AssociationRJSource::ServiceProviderASCE(
                    AssociationRJServiceProviderASCEReason::ProtocolVersionNotSupported,
                ),
            ),
            Rejection::TemporaryCongestion => (
                true,
                AssociationRJSource::ServiceProviderPresentation(Presentation::TemporaryCongestion),
            ),
            Rejection::LocalLimitExceeded => (
                true,
                AssociationRJSource::ServiceProviderPresentation(Presentation::LocalLimitExceeded),
            ),
            Rejection::Other { transient } => (
                transient,
                AssociationRJSource::ServiceUser(User::NoReasonGiven),
            ),
        };
        AssociationRJ {
            result: if transient {
                AssociationRJResult::Transient
            } else {
                AssociationRJResult::Permanent
            },
            source,
        }
    }
}
