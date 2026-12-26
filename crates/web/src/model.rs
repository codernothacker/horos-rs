use std::net::SocketAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use viewer_library::{AlbumId, StudyId, UnixTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebTls {
    /// PEM files.
    pub certificate: PathBuf,
    pub key: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSettings {
    pub enabled: bool,
    pub port: u16,
    /// Also other computers can connect. Without it only this one can.
    pub others: bool,
    /// Needed for other computers.
    pub tls: Option<WebTls>,
    /// Names of this computer that a browser may ask for, besides its addresses. A request for
    /// any other name is refused, because it was led here by somebody else.
    pub names: Vec<String>,
    /// Tells the network that the library is here, so that other viewers find it. Only with a
    /// certificate; and when other computers cannot connect, this computer alone is told.
    pub announce: bool,
    /// What others see then. Everybody can read it. Made up when it is empty.
    pub shown_as: String,
}

/// Whether other viewers can find the library, see [`WebSettings::announce`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Announced {
    #[default]
    No,
    Yes,
    /// The network is not one of a house, or something else keeps it from working.
    Failed,
}

impl Default for WebSettings {
    /// Off, and for this computer only.
    fn default() -> Self {
        Self {
            enabled: false,
            port: 3333,
            others: false,
            tls: None,
            names: Vec::new(),
            announce: false,
            shown_as: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebState {
    Off,
    Starting,
    Running {
        address: SocketAddr,
        others: bool,
        /// SHA-256 of the certificate, to compare with what the browser shows.
        fingerprint: Option<String>,
    },
    Failed(&'static str),
}

/// Who may log in, without the password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: AccountId,
    pub name: String,
    /// Only studies in one of these. `None` for all studies.
    pub albums: Option<Vec<AlbumId>>,
    /// May also take the files, and not only look at pictures.
    pub files: bool,
    /// May also bring files into the library.
    pub upload: bool,
    /// From this moment on it is as if the account were not there. It is not removed.
    pub until: Option<UnixTime>,
    /// What it may see besides the studies of its albums.
    pub shared: Vec<Share>,
    pub last_login: Option<UnixTime>,
}

impl Account {
    pub fn has_ended(&self, now: UnixTime) -> bool {
        self.until.is_some_and(|until| now >= until)
    }
}

/// A study that one account may see, with the images that it had at that time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Share {
    pub study: StudyId,
    /// How many there were, with reports and the like. What came later is not shared.
    pub images: u32,
    /// From this moment on it is not shared any more.
    pub until: Option<UnixTime>,
}

impl Share {
    pub fn has_ended(&self, now: UnixTime) -> bool {
        self.until.is_some_and(|until| now >= until)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountConfig {
    pub name: String,
    /// An empty list for an account that sees only what is shared with it.
    pub albums: Option<Vec<AlbumId>>,
    pub files: bool,
    pub upload: bool,
    pub until: Option<UnixTime>,
}

macro_rules! actions {
    ($($name:ident = $code:literal, $text:literal;)*) => {
        /// What somebody did.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Action { $($name,)* }

        impl Action {
            pub(crate) fn code(self) -> i64 {
                match self { $(Self::$name => $code,)* }
            }

            pub(crate) fn from_code(code: i64) -> Option<Self> {
                match code { $($code => Some(Self::$name),)* _ => None }
            }

            pub fn text(self) -> &'static str {
                match self { $(Self::$name => $text,)* }
            }
        }
    };
}

// The numbers are stored. Never change or reuse one.
actions! {
    LogIn = 1, "Logged in";
    LogInFailed = 2, "Log-in failed";
    LogInHeld = 3, "Log-in held back after failures";
    LogOut = 4, "Logged out";
    Search = 5, "Searched the studies";
    Open = 6, "Opened a study";
    Download = 7, "Downloaded a study";
    WebSearch = 8, "DICOMweb search";
    WebRetrieve = 9, "DICOMweb retrieve";
    Refused = 10, "Asked for something not allowed";
    View = 11, "Looked at images";
    Upload = 12, "Brought files";
    Ended = 13, "Log-in after the end of the account";
}

/// One line of the access log. It names the account and the study, never the patient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// The first and the last time of `count` equal ones shortly after each other.
    pub time: UnixTime,
    pub until: UnixTime,
    pub count: u32,
    /// `None` for a name that there is no account for.
    pub account: Option<String>,
    /// Address of the other computer.
    pub from: String,
    pub action: Action,
    pub study: Option<StudyId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WebEvent {
    /// See [`crate::WebServer::state`].
    State,
    /// Something new in the access log.
    Access,
    /// An account has brought a file for this study.
    Stored(StudyId),
}
