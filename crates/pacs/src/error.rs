use std::io;

use viewer_net::{ProtocolError, Rejection, Status};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a call failed. The text never holds patient data or paths, so it can
/// be logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("the {0} does not exist")]
    NotFound(&'static str),
    /// C-MOVE sends to our own listener.
    #[error("retrieving with C-MOVE needs the listener, which is not running")]
    ListenerOff,
    #[error(
        "the settings were made by a newer version (schema {found}, this program knows {known})"
    )]
    NewerVersion { found: i64, known: i64 },
    #[error("a routing rule or setting could not be stored or read")]
    Format,
    #[error("the disk is full")]
    DiskFull,
    /// The text of SQLite can quote values, so only its code is shown.
    #[error("database error ({:?})", .0.sqlite_error_code())]
    Database(rusqlite::Error),
    #[error("library: {0}")]
    Library(#[from] viewer_library::Error),
    #[error("could not start: {}", .0.kind())]
    Start(io::Error),
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Self::DiskFull,
            _ => Self::Database(e),
        }
    }
}

impl Error {
    pub(crate) fn is_disk_full(&self) -> bool {
        matches!(
            self,
            Self::DiskFull | Self::Library(viewer_library::Error::DiskFull)
        )
    }
}

macro_rules! reasons {
    ($($(#[$doc:meta])* $name:ident = $code:literal, $text:literal;)*) => {
        /// Why something did not work, for the activity log and the send
        /// queue. Fixed texts only.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
        #[non_exhaustive]
        pub enum Reason {
            $($(#[$doc])* #[error($text)] $name,)*
            /// DIMSE status of the other side.
            #[error("the node answered with status 0x{0:04X}")]
            Answer(u16),
        }

        impl Reason {
            pub(crate) fn code(self) -> i64 {
                match self {
                    $(Self::$name => $code,)*
                    Self::Answer(status) => 0x1_0000 + i64::from(status),
                }
            }

            pub(crate) fn from_code(code: i64) -> Self {
                match code {
                    $($code => Self::$name,)*
                    c => u16::try_from(c - 0x1_0000).map_or(Self::Internal, Self::Answer),
                }
            }
        }
    };
}

// The numbers are stored. Never change or reuse one.
reasons! {
    Internal = 0, "internal error";
    CannotConnect = 1, "no connection to the node";
    TimedOut = 2, "the node did not answer in time";
    ConnectionLost = 3, "the connection was lost";
    Aborted = 4, "the node broke off the association";
    NodeBusy = 5, "the node is busy";
    CallingAeRefused = 6, "the node does not know our AE title";
    CalledAeRefused = 7, "the node has another AE title";
    AssociationRefused = 8, "the node refused the association";
    CertificateRefused = 9, "the certificate of the node is not trusted";
    TlsFailed = 10, "the TLS connection failed";
    TlsFiles = 11, "a certificate or key file cannot be used";
    NotSupported = 12, "the node does not support this service";
    Protocol = 13, "the node broke the DICOM protocol";
    TooLarge = 14, "the object is too large";
    DiskFull = 15, "the disk is full";
    Storage = 16, "a file could not be read or written";
    Cancelled = 17, "cancelled";
    NotAccepted = 18, "the node does not accept this kind of object";
    CannotTranscode = 19, "the node does not accept the compression, and it cannot be undone here";
    Unreadable = 20, "the file cannot be sent";
    Missing = 21, "the object is no longer in the library";
    NothingFound = 22, "the node sent no objects";
    CountsDisagree = 23, "fewer or more objects arrived than announced";
    CountsUnknown = 24, "the node did not tell how many objects there are";
    /// Only in logs of earlier versions, which did not store the second one.
    KeptFirst = 25, "an object with a known UID but other content arrived; the first one was kept";
    Quarantined = 26, "the object is damaged or cannot be stored, and was moved to the quarantine";
    CannotListen = 27, "the address or port cannot be used";
    Library = 28, "the library could not store the object";
    InvalidSettings = 29, "the settings of the node cannot be used";
    /// Both are in the library, for the user to decide.
    KeptBoth = 31, "an object with a known UID but other content arrived; both were kept";
    TlsRefused = 30, "the node refused the TLS connection";
    /// Tried again, although a certificate that is missing does not come by
    /// itself: a node that is overloaded or restarts looks the same, and
    /// objects must not stay unsent for that. The number of tries is limited.
    TlsClosed = 32, "the connection ended after the TLS handshake; the node may refuse the secure connection or require a certificate";
    ListenerOff = 33, "the node sends with C-MOVE, which needs our listener, and that is not running";
    Login = 34, "the web service asks for a user name and a password, or refuses them";
    NotWeb = 35, "there is no DICOMweb or WADO service at the web address of the node";
    WebFailed = 36, "the web service answered with an error";
    NotProtected = 37, "the web service leads to an address without protection, which was refused";
    OtherObjects = 38, "the web service sent something else than was asked for";
    OpenLogin = 39, "a user name and a password are only sent over https://, and the web address of the node begins with http://";
    OtherServer = 40, "the web service passes on to another server, which was refused";
    /// The other way round: about what a node asked here.
    UnknownNode = 41, "refused: no node with this AE title and address";
    UnknownDestination = 42, "the node asked to send to an AE title that is not among the nodes that are sent to, or that several have";
    TooMuchAsked = 43, "the node asked for more than is answered at a time";
    NotAnswered = 44, "the node asked for something that could not be answered";
    NotSent = 45, "not all of the objects that the node asked for could be sent";
    /// Only of searches that repeat.
    NotChecked = 46, "the node does not check every condition; only studies that certainly meet them count";
}

impl Reason {
    /// Trying again later may help.
    pub fn is_temporary(self) -> bool {
        match self {
            Self::CannotConnect
            | Self::TimedOut
            | Self::ConnectionLost
            | Self::TlsClosed
            | Self::Aborted
            | Self::NodeBusy
            | Self::TlsFailed
            | Self::Protocol
            | Self::Storage
            | Self::Library
            | Self::WebFailed
            | Self::DiskFull
            | Self::Internal => true,
            // Out of resources; and processing failure, which this program
            // itself answers when its database is not available.
            Self::Answer(status) => {
                status & 0xFF00 == 0xA700 || Status(status) == Status::PROCESSING_FAILURE
            }
            _ => false,
        }
    }

    pub(crate) fn of(e: &viewer_net::Error) -> Self {
        use viewer_net::Error as E;
        match e {
            E::InvalidArgument(_) => Self::InvalidSettings,
            E::Connect(_) => Self::CannotConnect,
            E::Network(_) | E::ConnectionClosed => Self::ConnectionLost,
            E::Tls(rustls::Error::InvalidCertificate(_)) => Self::CertificateRefused,
            E::Tls(rustls::Error::AlertReceived(_)) => Self::TlsRefused,
            E::Tls(_) => Self::TlsFailed,
            E::TlsClosed => Self::TlsClosed,
            E::Timeout(_) => Self::TimedOut,
            E::Cancelled => Self::Cancelled,
            E::Rejected(r) => match r {
                Rejection::CallingAeNotRecognized => Self::CallingAeRefused,
                Rejection::CalledAeNotRecognized => Self::CalledAeRefused,
                Rejection::TemporaryCongestion
                | Rejection::LocalLimitExceeded
                | Rejection::Other { transient: true } => Self::NodeBusy,
                _ => Self::AssociationRefused,
            },
            E::PeerAborted(_) => Self::Aborted,
            E::Protocol(ProtocolError::UnsupportedProtocolVersion) => Self::AssociationRefused,
            E::Protocol(_) | E::Dataset => Self::Protocol,
            E::NoAcceptedContext | E::RoleNotAccepted => Self::NotSupported,
            E::DatasetTooLarge => Self::TooLarge,
            E::Storage(e) if is_disk_full(e) => Self::DiskFull,
            E::Storage(_) => Self::Storage,
            _ => Self::Internal,
        }
    }
}

impl From<viewer_fetch::Error> for Reason {
    fn from(e: viewer_fetch::Error) -> Self {
        use viewer_fetch::Error as E;
        match e {
            E::NoServer | E::NotReached => Self::CannotConnect,
            E::Certificate => Self::CertificateRefused,
            E::Tls => Self::TlsFailed,
            E::Login => Self::Login,
            E::Status(400 | 404..=406 | 410 | 415 | 501) | E::WebPage | E::Http => Self::NotWeb,
            E::Status(429 | 503) => Self::NodeBusy,
            E::Status(_) | E::Redirects => Self::WebFailed,
            E::NotProtected | E::RedirectNotProtected | E::RedirectInside => Self::NotProtected,
            E::RedirectElsewhere => Self::OtherServer,
            E::Empty => Self::NothingFound,
            E::TooLarge(_) => Self::TooLarge,
            E::TooSlow => Self::TimedOut,
            E::CutOff | E::NoLength => Self::ConnectionLost,
            E::DiskFull => Self::DiskFull,
            E::Cancelled => Self::Cancelled,
            E::Io(_) => Self::Storage,
            _ => Self::InvalidSettings,
        }
    }
}

fn is_disk_full(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}
