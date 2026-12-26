//! Settings, rows and events handed to the application.
//!
//! `Debug` of types with UIDs or patient data leaves them out.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use viewer_library::{ImageId, StudyFilter, StudyId, UnixTime};

use crate::auto::Earlier;
use crate::error::{Error, Reason, Result};
use crate::secret::Secret;

macro_rules! id {
    ($($(#[$doc:meta])* $name:ident)*) => {$(
        $(#[$doc])*
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        pub struct $name(pub i64);

        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl rusqlite::types::FromSql for $name {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                i64::column_result(v).map(Self)
            }
        }
    )*};
}

id!(NodeId RuleId JobId AutoId);

pub(crate) fn check_ae(title: &str) -> Result<()> {
    let printable = |b: u8| (0x20..0x7F).contains(&b) && b != b'\\';
    if title.trim().is_empty() || title.len() > 16 || !title.bytes().all(printable) {
        return Err(Error::Invalid(
            "an AE title has 1 to 16 letters, digits or signs, without accents and \\",
        ));
    }
    Ok(())
}

fn check_port(port: u16) -> Result<()> {
    if port == 0 {
        return Err(Error::Invalid("a port is a number from 1 to 65535"));
    }
    Ok(())
}

// Nodes

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RetrieveMethod {
    /// Objects arrive over our own connection.
    #[default]
    Get,
    /// The node opens a connection to our listener, and has to know our
    /// address under our AE title.
    Move,
    /// From the web address of the node, a study or series at once (DICOMweb, WADO-RS).
    WadoRs,
    /// From the web address of the node, one object after the other (WADO-URI). Which there
    /// are is asked with C-FIND.
    WadoUri,
}

impl RetrieveMethod {
    /// Needs [`NodeConfig::web`].
    pub fn is_web(self) -> bool {
        matches!(self, Self::WadoRs | Self::WadoUri)
    }
}

/// The web service of a node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeWeb {
    /// Of the DICOMweb service, below which `studies` is, or that of WADO-URI. As it was
    /// typed, without a name and a password.
    pub address: String,
    /// Blank when the server asks for none.
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: Secret,
    /// SHA-256 of the certificate that the user has compared and confirmed. `None` trusts
    /// those of the operating system.
    #[serde(default)]
    pub certificate: Option<[u8; 32]>,
    /// The user has agreed to a connection that anybody on the way can read.
    #[serde(default)]
    pub plain: bool,
    /// Searches go there as well (QIDO-RS). Such a node needs no DICOM connection.
    #[serde(default)]
    pub query: bool,
}

impl NodeWeb {
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            user: String::new(),
            password: Secret::default(),
            certificate: None,
            plain: false,
            query: false,
        }
    }

    /// A name or a password is set, and others on the way to the service could read it. Such a
    /// login is never sent.
    pub fn has_open_login(&self) -> bool {
        let address: Result<viewer_fetch::Address, _> = self.address.parse();
        let open = address.is_ok_and(|a| !a.is_secure() && !a.is_here());
        open && !(self.user.is_empty() && self.password.is_empty())
    }

    pub(crate) fn check(&self) -> Result<()> {
        let address: viewer_fetch::Address = match self.address.parse() {
            Ok(address) => address,
            Err(viewer_fetch::Error::LoginInAddress) => {
                return Err(Error::Invalid(
                    "a name and a password do not belong into the web address, but into their fields",
                ));
            }
            Err(_) => return Err(Error::Invalid("this is not a web address")),
        };
        if !address.is_secure() && !self.plain {
            return Err(Error::Invalid(
                "a web address without protection has to be allowed first",
            ));
        }
        if self.has_open_login() {
            return Err(Error::Invalid(
                "a user name and a password need a web address with https://",
            ));
        }
        if !address.is_secure() && self.certificate.is_some() {
            return Err(Error::Invalid("only https:// has a certificate"));
        }
        if self.user.contains(':') || self.user.len() > 256 || self.user.contains(char::is_control)
        {
            return Err(Error::Invalid("a user name cannot be this one"));
        }
        Ok(())
    }
}

/// Certificate files are PEM. Only their paths are stored.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeTls {
    /// Trusted certificates. `None` trusts those of the operating system.
    pub roots: Option<PathBuf>,
    /// Certificate chain and key to show to the node, if it asks for one.
    pub identity: Option<TlsIdentity>,
    /// Name in the certificate, when it is not the host.
    pub server_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsIdentity {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

/// How objects are sent to a node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendFormat {
    /// As the files are, and without compression where the node does not take that.
    #[default]
    Stored,
    /// Always Explicit VR Little Endian.
    ExplicitVr,
    /// Always Implicit VR Little Endian, which every node has to know.
    ImplicitVr,
    /// What is not compressed yet as JPEG 2000 without loss, if the node takes it.
    Jpeg2000,
}

/// What some nodes need, and most do not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeOptions {
    pub send_as: SendFormat,
    /// Seconds until the node has to take the connection.
    pub connect_limit: u32,
    /// Seconds until it has to answer each request.
    pub answer_limit: u32,
    /// Specific Character Set that searches are written with, one of [`CHARACTER_SETS`], and that
    /// answers are read with when they do not name theirs. `None` asks in UTF-8.
    pub character_set: Option<String>,
}

/// For [`NodeOptions::character_set`], those that this program can write.
pub const CHARACTER_SETS: [&str; 13] = [
    "ISO_IR 100",
    "ISO_IR 101",
    "ISO_IR 109",
    "ISO_IR 110",
    "ISO_IR 144",
    "ISO_IR 126",
    "ISO_IR 127",
    "ISO_IR 138",
    "ISO_IR 166",
    "ISO_IR 13",
    "GB18030",
    "GBK",
    "ISO_IR 192",
];

impl Default for NodeOptions {
    fn default() -> Self {
        Self {
            send_as: SendFormat::default(),
            connect_limit: 10,
            answer_limit: 120,
            character_set: None,
        }
    }
}

impl NodeOptions {
    fn check(&self) -> Result<()> {
        if ![self.connect_limit, self.answer_limit]
            .iter()
            .all(|n| (1..=3600).contains(n))
        {
            return Err(Error::Invalid("a time limit is from 1 to 3600 seconds"));
        }
        match &self.character_set {
            Some(set) if !CHARACTER_SETS.contains(&set.as_str()) => {
                Err(Error::Invalid("this character set is not known"))
            }
            _ => Ok(()),
        }
    }
}

/// Another DICOM system.
///
/// A sender is taken for this node when it has the same AE title, and by its
/// address where several nodes share the title. That is a guess for the
/// activity log and the routing rules, **not authentication**: for that, use
/// TLS with [`ListenerTls::client_roots`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeConfig {
    /// Shown to the user and in the activity log. Unique.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub ae_title: String,
    pub tls: Option<NodeTls>,
    pub retrieve: RetrieveMethod,
    pub for_query: bool,
    pub for_send: bool,
    pub web: Option<NodeWeb>,
    pub options: NodeOptions,
}

impl NodeConfig {
    /// For query and send, with C-GET and without TLS.
    pub fn new(
        name: impl Into<String>,
        host: impl Into<String>,
        port: u16,
        ae_title: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            port,
            ae_title: ae_title.into(),
            tls: None,
            retrieve: RetrieveMethod::default(),
            for_query: true,
            for_send: true,
            web: None,
            options: NodeOptions::default(),
        }
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::Invalid("a node needs a name"));
        }
        if self.host.is_empty() || self.host.contains(|c: char| c.is_whitespace() || c == '/') {
            return Err(Error::Invalid("a node needs a host name or an IP address"));
        }
        check_port(self.port)?;
        self.options.check()?;
        match &self.web {
            Some(web) => web.check()?,
            None if self.retrieve.is_web() => {
                return Err(Error::Invalid("WADO needs the web address of the node"));
            }
            None => {}
        }
        if self.is_web_only() {
            return match self.retrieve {
                RetrieveMethod::WadoRs => Ok(()),
                _ => Err(Error::Invalid(
                    "a node that is searched over the web is retrieved from with WADO-RS",
                )),
            };
        }
        check_ae(&self.ae_title)
    }

    /// Everything goes over the web, and it has no AE title that somebody would know.
    pub fn is_web_only(&self) -> bool {
        self.web.as_ref().is_some_and(|w| w.query) && !self.for_send
    }

    /// Searches go over the web.
    pub(crate) fn web_query(&self) -> Option<&NodeWeb> {
        self.web.as_ref().filter(|w| w.query)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: NodeId,
    pub config: NodeConfig,
}

// Settings

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenerTls {
    pub identity: TlsIdentity,
    /// Accept only clients with a certificate from one of these.
    pub client_roots: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListenerSettings {
    /// Take objects that others send.
    pub enabled: bool,
    /// Let the nodes search and retrieve: those that call from the address of a node with its
    /// AE title, and nobody else. Independent of `enabled`.
    pub answers: bool,
    /// Other computers cannot reach the default, 127.0.0.1.
    pub address: IpAddr,
    pub port: u16,
    /// Take objects only from these calling AE titles. `None` accepts all. This keeps out
    /// mistakes, not attackers, since any program can claim any title.
    pub allowed_callers: Option<Vec<String>>,
    pub tls: Option<ListenerTls>,
}

impl Default for ListenerSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            answers: false,
            address: Ipv4Addr::LOCALHOST.into(),
            port: 11112,
            allowed_callers: None,
            tls: None,
        }
    }
}

impl ListenerSettings {
    /// Something of it is switched on.
    pub fn runs(&self) -> bool {
        self.enabled || self.answers
    }

    /// Other computers can reach the listener, and nothing limits who may
    /// store objects.
    pub fn is_exposed(&self) -> bool {
        self.enabled
            && !self.address.is_loopback()
            && self.allowed_callers.is_none()
            && self.tls.is_none()
    }
}

/// When a file is sent again after a failure that may pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryPolicy {
    /// Doubled after every failure.
    pub first_delay: Duration,
    pub max_delay: Duration,
    /// Attempts in all, then the file has failed.
    pub max_attempts: u32,
}

impl Default for RetryPolicy {
    /// Over about a day.
    fn default() -> Self {
        Self {
            first_delay: Duration::from_secs(30),
            max_delay: Duration::from_secs(3600),
            max_attempts: 30,
        }
    }
}

impl RetryPolicy {
    /// Before the next attempt, after this many.
    pub(crate) fn delay(&self, attempts: u32) -> Duration {
        let factor = 1u32 << attempts.saturating_sub(1).min(20);
        self.first_delay.saturating_mul(factor).min(self.max_delay)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Our own name, for the listener and for connections to nodes.
    pub ae_title: String,
    pub listener: ListenerSettings,
    pub retry: RetryPolicy,
    /// How long the activity log and finished send jobs are kept.
    pub keep_activity_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ae_title: "VIEWER".into(),
            listener: ListenerSettings::default(),
            retry: RetryPolicy::default(),
            keep_activity_days: 90,
        }
    }
}

impl Settings {
    pub(crate) fn check(&self) -> Result<()> {
        check_ae(&self.ae_title)?;
        check_port(self.listener.port)?;
        if let Some(callers) = &self.listener.allowed_callers {
            if callers.is_empty() {
                return Err(Error::Invalid("the list of allowed AE titles is empty"));
            }
            callers.iter().try_for_each(|c| check_ae(c))?;
        }
        if self.retry.max_attempts == 0 {
            return Err(Error::Invalid("at least one attempt to send is needed"));
        }
        if self.keep_activity_days == 0 {
            return Err(Error::Invalid(
                "the activity log is kept for at least a day",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerState {
    Off,
    Starting,
    Running {
        address: SocketAddr,
        /// Show a warning, see [`ListenerSettings::is_exposed`].
        exposed: bool,
    },
    /// Tried again from time to time while it is switched on.
    Failed(Reason),
}

// Routing

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    Received,
    Imported,
    Both,
}

/// Minutes since midnight, local time. `from` is included, `to` is not. May
/// go over midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeWindow {
    pub from: u16,
    pub to: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule {
    #[default]
    Now,
    After(Duration),
    /// Starts only within this time of day. Files not sent by its end wait
    /// for the next day.
    Daily(TimeWindow),
}

impl Schedule {
    pub(crate) fn check(&self) -> Result<()> {
        match self {
            Self::Daily(w) if w.from >= 1440 || w.to > 1440 || w.from == w.to => Err(
                Error::Invalid("the time window is empty or not within a day"),
            ),
            _ => Ok(()),
        }
    }
}

/// Send objects on by themselves. Every object is queued once per rule and
/// node, and never for a node that it came from.
#[derive(Clone, PartialEq)]
pub struct RuleConfig {
    pub name: String,
    pub enabled: bool,
    pub node: NodeId,
    /// Which studies. Tested when objects arrive.
    pub filter: StudyFilter,
    pub trigger: Trigger,
    /// Leave out reports, presentation states and other objects without
    /// pixels.
    pub images_only: bool,
    pub schedule: Schedule,
    /// Along with a study also earlier ones of the patient that are in the library, whether they
    /// match the filter or not.
    pub earlier: Option<Earlier>,
}

impl std::fmt::Debug for RuleConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuleConfig")
            .field("node", &self.node)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: RuleId,
    pub config: RuleConfig,
}

/// What came of applying a rule by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub jobs: Vec<JobId>,
    /// Queued files.
    pub files: u32,
    /// Studies that do not match its filter.
    pub others: u32,
    /// Files that are not sent, because they came from this node.
    pub from_there: u32,
    /// Earlier studies that go along.
    pub earlier: u32,
}

// Sending

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileState {
    /// Not sent yet, or to be tried again.
    Waiting,
    Sent,
    Failed,
    /// Deleted from the library before it was sent.
    Missing,
    Cancelled,
}

impl FileState {
    pub(crate) fn from_code(code: i64) -> Self {
        match code {
            0 => Self::Waiting,
            1 => Self::Sent,
            3 => Self::Missing,
            4 => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

/// Files by state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobCounts {
    pub waiting: u32,
    pub sent: u32,
    pub failed: u32,
    pub missing: u32,
    pub cancelled: u32,
}

impl JobCounts {
    pub fn total(&self) -> u32 {
        self.waiting + self.sent + self.failed + self.missing + self.cancelled
    }

    pub fn is_finished(&self) -> bool {
        self.waiting == 0
    }

    /// Every file was accepted by the node.
    pub fn is_complete(&self) -> bool {
        self.sent == self.total()
    }
}

/// Files on their way to one node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendJob {
    pub id: JobId,
    pub node: NodeId,
    /// `None` when the user started it, or the rule is deleted.
    pub rule: Option<RuleId>,
    pub created: UnixTime,
    pub counts: JobCounts,
    /// The next attempt, when files wait for one.
    pub next_attempt: Option<UnixTime>,
    /// The latest problem.
    pub problem: Option<Reason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendFile {
    pub image: ImageId,
    pub state: FileState,
    pub attempts: u32,
    pub problem: Option<Reason>,
}

// Activity

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityKind {
    Receive,
    /// Objects with a known UID and other content. The reason tells what was
    /// kept.
    Conflict,
    Query,
    Retrieve,
    Send,
    /// Objects queued by a routing rule.
    Route,
    Test,
    /// A node searched here.
    Answer,
    /// A node had objects sent, to itself or to another one.
    Deliver,
}

impl ActivityKind {
    const ALL: [Self; 9] = [
        Self::Receive,
        Self::Conflict,
        Self::Query,
        Self::Retrieve,
        Self::Send,
        Self::Route,
        Self::Test,
        Self::Answer,
        Self::Deliver,
    ];

    pub(crate) fn code(self) -> i64 {
        self as i64
    }

    pub(crate) fn from_code(code: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.code() == code)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActivityCounts {
    pub ok: u32,
    /// Of `ok`: already in the library.
    pub duplicates: u32,
    /// Of `ok`: accepted by the node with a warning.
    pub warnings: u32,
    pub failed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityResult {
    Success,
    Partial,
    Failed,
    Cancelled,
}

/// One line of the activity log. Objects received or sent shortly after each
/// other are counted in one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub id: i64,
    pub time: UnixTime,
    /// Time of the latest object.
    pub until: UnixTime,
    /// Name of the node then. `None` for a sender that is not a known node.
    pub node: Option<String>,
    pub kind: ActivityKind,
    pub counts: ActivityCounts,
    pub result: ActivityResult,
    pub reason: Option<Reason>,
}

// Events

/// What changed, so that the application can read it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    Listener(ListenerState),
    /// An object was received into this study.
    Received(StudyId),
    /// A send job was made, or one of its files has a new state.
    Job(JobId),
    Activity,
    /// A search that repeats has begun, found something or ended.
    Auto(AutoId),
}

/// How an object came into the library. The numbers are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Received,
    Imported,
}
