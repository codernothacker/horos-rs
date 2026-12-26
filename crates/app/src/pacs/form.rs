//! What a user can type for a search and for nodes, and what it means. Nothing here draws.

use crate::browser::{date_in_field, read_date};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use viewer_pacs::{
    Born, ListenerSettings, ListenerTls, NodeConfig, NodeId, NodeOptions, NodeTls, NodeWeb, OwnKey,
    RetrieveMethod, Secret, SendFormat, StudySearch, TimeWindow, TlsIdentity,
};

/// Days counted back from today. Without an end, also later ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Days {
    pub from: u32,
    pub until: Option<u32>,
}

/// Modalities with a box of their own. The field takes any.
pub const BOXES: [&str; 11] = [
    "CT", "MR", "CR", "DX", "US", "MG", "XA", "RF", "NM", "PT", "OT",
];

/// Conditions of a search, as typed.
#[derive(Clone, Default, PartialEq)]
pub struct SearchForm {
    pub name: String,
    pub id: String,
    pub accession: String,
    pub description: String,
    pub from: String,
    pub to: String,
    /// The dates were chosen as days before today, and what they were then.
    pub days: Option<(Days, [String; 2])>,
    /// Any of these, with commas or spaces between them.
    pub modalities: String,
    pub born: String,
    pub born_when: Born,
    pub physician: String,
    pub institution: String,
    pub comments: String,
    /// Its number, as Horos asks for it.
    pub status: Option<u8>,
    /// Number or keyword of any other attribute, and its value.
    pub own_key: String,
    pub own_value: String,
}

/// Words with commas or spaces between them, each once.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split([',', ';', ' ', '\\']).map(str::trim) {
        if !word.is_empty() && !out.iter().any(|w| w == word) {
            out.push(word.into());
        }
    }
    out
}

impl SearchForm {
    pub fn read(&self, limit: Option<u32>) -> Result<StudySearch, String> {
        let (date_from, date_to) = (read_date(&self.from)?, read_date(&self.to)?);
        if let (Some(from), Some(to)) = (&date_from, &date_to)
            && from > to
        {
            return Err("The first date is after the last one.".into());
        }
        let value = self.own_value.trim();
        let own = match (self.own_key.trim(), value) {
            (_, "") => None,
            ("", _) => {
                return Err("Write which attribute has this value, such as 0010,1010.".into());
            }
            (key, value) => {
                let key = OwnKey::read(key);
                let key = key.ok_or(
                    "The other attribute is not known, or cannot be searched for. Write it as \
                     0010,1010 or as PatientAge.",
                )?;
                Some((key, value.into()))
            }
        };
        Ok(StudySearch {
            patient_name: self.name.clone(),
            patient_id: self.id.clone(),
            accession_number: self.accession.clone(),
            description: self.description.clone(),
            date_from,
            date_to,
            modalities: words(&self.modalities.to_uppercase()),
            birth_date: read_date(&self.born)?,
            born: self.born_when,
            referring_physician: self.physician.clone(),
            institution: self.institution.clone(),
            comments: self.comments.clone(),
            status: self.status,
            own,
            limit,
        })
    }

    /// Dates from so many days ago until today.
    pub fn last_days(&mut self, days: u32) {
        self.choose_days(Days {
            from: days,
            until: None,
        });
    }

    pub fn choose_days(&mut self, days: Days) {
        let today = chrono::Local::now().date_naive();
        let day = |ago: u32| {
            let day = today.checked_sub_days(chrono::Days::new(ago.into()));
            date_in_field(&day.unwrap_or(today).format("%Y%m%d").to_string())
        };
        let until = days.until.map(&day);
        (self.from, self.to) = (day(days.from), until.unwrap_or_default());
        self.days = Some((days, [self.from.clone(), self.to.clone()]));
    }

    /// The days before today, when they were chosen so and not changed since.
    pub fn relative(&self) -> Option<Days> {
        let (days, [from, to]) = self.days.as_ref()?;
        (*from == self.from && *to == self.to).then_some(*days)
    }

    pub fn has_modality(&self, modality: &str) -> bool {
        let typed = words(&self.modalities);
        typed.iter().any(|m| m.eq_ignore_ascii_case(modality))
    }

    /// What else is in the field stays there.
    pub fn set_modality(&mut self, modality: &str, on: bool) {
        let mut all = words(&self.modalities.to_uppercase());
        all.retain(|m| m != modality);
        if on {
            all.push(modality.into());
        }
        self.modalities = all.join(", ");
    }
}

/// Nothing in it makes the answer shorter: it asks for the whole archive.
pub fn is_everything(search: &StudySearch) -> bool {
    search.is_everything()
}

fn path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.into())
}

fn shown(path: Option<&PathBuf>) -> String {
    path.map_or_else(String::new, |p| p.to_string_lossy().into_owned())
}

/// Certificate and key belong together.
fn identity(certificate: &str, key: &str) -> Result<Option<TlsIdentity>, String> {
    match (path(certificate), path(key)) {
        (None, None) => Ok(None),
        (Some(certificate), Some(key)) => Ok(Some(TlsIdentity { certificate, key })),
        _ => Err("Our own certificate needs both files, the certificate and its key.".into()),
    }
}

fn port(text: &str) -> Result<u16, String> {
    match text.trim().parse() {
        Ok(0) | Err(_) => Err("A port is a number from 1 to 65535.".into()),
        Ok(port) => Ok(port),
    }
}

/// Somebody on the way can read what is searched for or retrieved.
pub fn is_plain(c: &NodeConfig) -> bool {
    let web = c.web.as_ref().filter(|w| w.query || c.retrieve.is_web());
    let open = web.is_some_and(|w| {
        let address: Result<viewer_fetch::Address, _> = w.address.parse();
        !address.is_ok_and(|a| a.is_secure())
    });
    open || (!c.is_web_only() && c.tls.is_none())
}

pub const OPEN_LOGIN: &str = "A user name and a password are only sent over https://. Ask for \
    such an address, or leave both empty.";

/// The web service of a node as typed.
#[derive(Clone, Default, PartialEq)]
pub struct WebForm {
    pub address: String,
    pub user: String,
    /// Typed now. Nothing means the one that is stored.
    pub password: String,
    stored: Secret,
    /// The server that the stored one is for. Another one never gets it.
    server: Option<Server>,
    /// Compared and confirmed by the user.
    pub certificate: Option<[u8; 32]>,
    pub plain: bool,
    pub query: bool,
}

/// Whether it is protected, its name and its port.
type Server = (bool, String, u16);

fn server(address: &str) -> Option<Server> {
    let address: viewer_fetch::Address = address.parse().ok()?;
    let name = address.server().to_owned();
    Some((address.is_secure(), name, address.port()))
}

impl WebForm {
    fn of(web: &NodeWeb) -> Self {
        Self {
            address: web.address.clone(),
            user: web.user.clone(),
            password: String::new(),
            stored: web.password.clone(),
            server: server(&web.address),
            certificate: web.certificate,
            plain: web.plain,
            query: web.query,
        }
    }

    pub fn is_open(&self) -> bool {
        let address: Result<viewer_fetch::Address, _> = self.address.parse();
        address.is_ok_and(|a| !a.is_secure())
    }

    /// There is a login, but it would not be sent.
    pub fn has_open_login(&self) -> bool {
        let address: Result<viewer_fetch::Address, _> = self.address.parse();
        address.is_ok_and(|a| !a.is_secure() && !a.is_here())
            && !(self.user.trim().is_empty() && self.password.is_empty())
    }

    /// A password is stored, and would be used.
    pub fn has_password(&self) -> bool {
        !self.stored.is_empty() && self.server == server(&self.address)
    }

    fn read(&self) -> Result<NodeWeb, String> {
        let password = match self.password.is_empty() {
            false => Secret::new(&self.password).ok_or("Windows cannot keep the password.")?,
            // Without a name there is no login any more.
            true if self.user.trim().is_empty() => Secret::default(),
            true if self.has_password() => self.stored.clone(),
            true if !self.stored.is_empty() => {
                return Err("Type the password again, as the web address is another one.".into());
            }
            true => Secret::default(),
        };
        let web = NodeWeb {
            address: self.address.trim().into(),
            user: self.user.trim().into(),
            password,
            certificate: self.certificate.filter(|_| !self.is_open()),
            plain: self.plain && self.is_open(),
            query: self.query,
        };
        match web.has_open_login() {
            true => Err(OPEN_LOGIN.into()),
            false => Ok(web),
        }
    }
}

/// A node as typed.
#[derive(Clone, PartialEq)]
pub struct NodeForm {
    /// None for one that is not stored yet.
    pub id: Option<NodeId>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub ae_title: String,
    pub encrypted: bool,
    pub roots: String,
    pub certificate: String,
    pub key: String,
    pub server_name: String,
    pub retrieve: RetrieveMethod,
    pub for_query: bool,
    pub for_send: bool,
    pub web: WebForm,
    pub send_as: SendFormat,
    /// Seconds.
    pub connect: String,
    pub answer: String,
    pub character_set: Option<String>,
}

impl NodeForm {
    pub fn empty() -> Self {
        let options = NodeOptions::default();
        Self {
            id: None,
            name: String::new(),
            host: String::new(),
            port: "104".into(),
            ae_title: String::new(),
            encrypted: false,
            roots: String::new(),
            certificate: String::new(),
            key: String::new(),
            server_name: String::new(),
            retrieve: RetrieveMethod::default(),
            for_query: true,
            for_send: true,
            web: WebForm::default(),
            send_as: options.send_as,
            connect: options.connect_limit.to_string(),
            answer: options.answer_limit.to_string(),
            character_set: None,
        }
    }

    /// Whether something is set that most nodes do not need.
    pub fn has_options(&self) -> bool {
        let usual = Self::empty();
        (
            self.send_as,
            &self.connect,
            &self.answer,
            &self.character_set,
        ) != (usual.send_as, &usual.connect, &usual.answer, &None)
    }

    fn options(&self) -> Result<NodeOptions, String> {
        let limit = |text: &str| match text.trim().parse() {
            Ok(n @ 1..=3600) => Ok(n),
            _ => Err("A time limit is a number of seconds, up to 3600 for an hour."),
        };
        Ok(NodeOptions {
            send_as: self.send_as,
            connect_limit: limit(&self.connect)?,
            answer_limit: limit(&self.answer)?,
            character_set: self.character_set.clone(),
        })
    }

    pub fn of(id: NodeId, c: &NodeConfig) -> Self {
        let tls = c.tls.clone().unwrap_or_default();
        Self {
            id: Some(id),
            name: c.name.clone(),
            host: c.host.clone(),
            port: c.port.to_string(),
            ae_title: c.ae_title.clone(),
            encrypted: c.tls.is_some(),
            roots: shown(tls.roots.as_ref()),
            certificate: shown(tls.identity.as_ref().map(|i| &i.certificate)),
            key: shown(tls.identity.as_ref().map(|i| &i.key)),
            server_name: tls.server_name.unwrap_or_default(),
            retrieve: c.retrieve,
            for_query: c.for_query,
            for_send: c.for_send,
            web: c.web.as_ref().map(WebForm::of).unwrap_or_default(),
            send_as: c.options.send_as,
            connect: c.options.connect_limit.to_string(),
            answer: c.options.answer_limit.to_string(),
            character_set: c.options.character_set.clone(),
        }
    }

    /// Only the web address is needed: it is not sent to, and searched over the web.
    pub fn is_web_only(&self) -> bool {
        self.for_query
            && !self.for_send
            && self.web.query
            && self.retrieve == RetrieveMethod::WadoRs
    }

    pub fn read(&self) -> Result<NodeConfig, String> {
        if self.is_web_only() {
            let place = server(&self.web.address);
            let (_, host, port) = place.ok_or("The web address of the node is not complete.")?;
            let mut config = NodeConfig::new(self.name.trim(), host, port, "");
            (config.retrieve, config.for_send) = (self.retrieve, false);
            config.web = Some(self.web.read()?);
            return Ok(config);
        }
        let tls = match self.encrypted {
            false => None,
            true => Some(NodeTls {
                roots: path(&self.roots),
                identity: identity(&self.certificate, &self.key)?,
                server_name: Some(self.server_name.trim().to_owned()).filter(|n| !n.is_empty()),
            }),
        };
        let mut config = NodeConfig::new(
            self.name.trim(),
            self.host.trim(),
            port(&self.port)?,
            self.ae_title.trim(),
        );
        config.tls = tls;
        config.options = self.options()?;
        config.retrieve = self.retrieve;
        config.for_query = self.for_query;
        config.for_send = self.for_send;
        if self.for_query && self.retrieve.is_web() {
            let mut web = self.web.read()?;
            web.query &= self.retrieve == RetrieveMethod::WadoRs;
            config.web = Some(web);
        } else if self.retrieve.is_web() {
            config.retrieve = RetrieveMethod::default();
        }
        Ok(config)
    }
}

/// Who can reach the listener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Programs on this computer only.
    Here,
    /// Every network that this computer is in.
    Everywhere,
    /// One address of this computer.
    One,
}

/// The listener as typed.
#[derive(Clone, PartialEq)]
pub struct ListenerForm {
    pub ae_title: String,
    pub enabled: bool,
    pub answers: bool,
    pub reach: Reach,
    pub address: String,
    pub port: String,
    /// Empty accepts all.
    pub callers: String,
    pub encrypted: bool,
    pub certificate: String,
    pub key: String,
    pub client_roots: String,
}

impl ListenerForm {
    pub fn of(ae_title: &str, l: &ListenerSettings) -> Self {
        let reach = match l.address {
            a if a.is_loopback() => Reach::Here,
            a if a.is_unspecified() => Reach::Everywhere,
            _ => Reach::One,
        };
        let identity = l.tls.as_ref().map(|t| &t.identity);
        let roots = l.tls.as_ref().and_then(|t| t.client_roots.as_ref());
        Self {
            ae_title: ae_title.into(),
            enabled: l.enabled,
            answers: l.answers,
            reach,
            address: match reach {
                Reach::One => l.address.to_string(),
                _ => String::new(),
            },
            port: l.port.to_string(),
            callers: l.allowed_callers.clone().unwrap_or_default().join(", "),
            encrypted: l.tls.is_some(),
            certificate: shown(identity.map(|i| &i.certificate)),
            key: shown(identity.map(|i| &i.key)),
            client_roots: shown(roots),
        }
    }

    pub fn read(&self) -> Result<ListenerSettings, String> {
        let address = match self.reach {
            Reach::Here => Ipv4Addr::LOCALHOST.into(),
            Reach::Everywhere => Ipv4Addr::UNSPECIFIED.into(),
            Reach::One => self.address.trim().parse().map_err(
                |_| "The address must be an IP address of this computer, such as 192.0.2.10.",
            )?,
        };
        // AE titles can have spaces inside.
        let callers = self.callers.split([',', ';']).map(str::trim);
        let callers: Vec<String> = callers
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
            .collect();
        let tls = match self.encrypted {
            false => None,
            true => Some(ListenerTls {
                identity: identity(&self.certificate, &self.key)?
                    .ok_or("An encrypted listener needs a certificate and its key.")?,
                client_roots: path(&self.client_roots),
            }),
        };
        Ok(ListenerSettings {
            enabled: self.enabled,
            answers: self.answers,
            address,
            port: port(&self.port)?,
            allowed_callers: (!callers.is_empty()).then_some(callers),
            tls,
        })
    }
}

/// Only programs on this computer can connect.
fn is_here(address: IpAddr) -> bool {
    match address {
        IpAddr::V6(v6) => v6 == Ipv6Addr::LOCALHOST,
        v4 => v4.is_loopback(),
    }
}

/// Whether the user has to be asked first: others can reach the listener then, and this is
/// not what the user has agreed to before.
pub fn must_ask(before: &ListenerSettings, after: &ListenerSettings) -> bool {
    after.runs() && !is_here(after.address) && before != after
}

fn place(l: &ListenerSettings) -> String {
    match l.address {
        a if a.is_unspecified() => format!("on every address of this computer, port {}", l.port),
        a => format!("on {a}, port {}", l.port),
    }
}

/// What the listener does with these settings, in full sentences.
pub fn listener_text(l: &ListenerSettings) -> String {
    if !l.runs() {
        return "Off. Nobody can send images to this viewer or search it.".into();
    }
    let mut text = format!("The viewer listens {}. ", place(l));
    if is_here(l.address) {
        text += match (l.enabled, l.answers) {
            (true, false) => "Only programs on this computer can send images to it.",
            (false, _) => "Only nodes on this computer can search it and fetch images.",
            (true, true) => {
                "Only programs on this computer can send images to it, and only nodes on this \
                 computer can search it and fetch images."
            }
        };
        return text;
    }
    if l.answers {
        text += "The nodes in the list can search the whole library and fetch images, each from \
                 its own address. ";
        text += match &l.tls {
            Some(t) if t.client_roots.is_some() => "",
            Some(_) => "Somebody in the network could pretend to be one of them. ",
            None => {
                "Somebody in the network could pretend to be one of them, and read names and \
                 images on their way. "
            }
        };
    }
    if !l.enabled {
        text += match &l.tls {
            Some(_) => "Connections are encrypted. Nobody can send images to it.",
            None => "Connections are not encrypted. Nobody can send images to it.",
        };
        return text;
    }
    text += "Others on the network can send images to it, and these are stored in the library. ";
    text += match (&l.tls, &l.allowed_callers) {
        (Some(t), _) if t.client_roots.is_some() => {
            "Connections are encrypted, and only senders with a trusted certificate are accepted."
        }
        (Some(_), Some(_)) => {
            "Connections are encrypted. Only the listed AE titles are accepted, but anyone can \
             claim one."
        }
        (Some(_), None) => "Connections are encrypted, but every sender is accepted.",
        (None, Some(_)) => {
            "Connections are not encrypted. Only the listed AE titles are accepted, but anyone \
             can claim one."
        }
        (None, None) => "Connections are not encrypted, and every sender is accepted.",
    };
    text
}

/// Minutes after midnight from `HH:MM`.
fn minutes(text: &str) -> Option<u16> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub fn window(from: &str, to: &str) -> Result<TimeWindow, String> {
    match (minutes(from), minutes(to)) {
        (Some(from), Some(to)) if from != to => Ok(TimeWindow { from, to }),
        _ => Err("Write the times as 18:30, and not both the same.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_for_everything_is_recognised() {
        let read = |change: fn(&mut SearchForm)| {
            let mut form = SearchForm::default();
            change(&mut form);
            form.read(Some(5)).unwrap()
        };
        assert!(is_everything(&read(|_| {})));
        assert!(is_everything(&read(|f| f.name = " * ".into())));
        assert!(is_everything(&read(|f| f.id = "?*".into())));
        assert!(!is_everything(&read(|f| f.name = "doe*".into())));
        assert!(!is_everything(&read(|f| f.modalities = "ct".into())));
        assert!(!is_everything(&read(|f| f.last_days(7))));
        assert!(!is_everything(&read(|f| f.accession = "1".into())));
        assert!(!is_everything(&read(|f| f.description = "knee".into())));
        assert!(!is_everything(&read(|f| f.born = "1970-01-31".into())));
        assert!(!is_everything(&read(|f| f.status = Some(0))));
        assert_eq!(read(|_| {}).limit, Some(5));
    }

    #[test]
    fn a_form_is_the_same_after_it_was_stored() {
        let form = SearchForm {
            name: "doe".into(),
            id: "7".into(),
            accession: "A".into(),
            description: "knee".into(),
            from: date_in_field("20260131"),
            to: date_in_field("20260201"),
            days: None,
            modalities: "CT, MR".into(),
            born: date_in_field("19700131"),
            born_when: Born::After,
            physician: "weber".into(),
            institution: "clinic".into(),
            comments: "seen".into(),
            status: Some(3),
            own_key: "PatientAge".into(),
            own_value: "055Y".into(),
        };
        let search = form.read(None).unwrap();
        assert!(SearchForm::of(&search) == form);
        assert_eq!(search.birth_date.as_deref(), Some("19700131"));
        let wrong = |change: fn(&mut SearchForm)| {
            let mut form = SearchForm::default();
            change(&mut form);
            form.read(None).unwrap_err()
        };
        assert!(wrong(|f| f.born = "1970".into()).contains("not complete"));
        assert!(wrong(|f| f.own_value = "x".into()).contains("Write which"));
        let unknown = |f: &mut SearchForm| {
            (f.own_key, f.own_value) = ("Nothing".into(), "x".into());
        };
        assert!(wrong(unknown).contains("not known"));
        // Days before today are only kept while the dates are as they were chosen.
        let mut form = SearchForm::default();
        form.last_days(7);
        assert_eq!(form.relative().map(|d| (d.from, d.until)), Some((7, None)));
        form.to = "2026-01-01".into();
        assert_eq!(form.relative(), None);
    }

    #[test]
    fn boxes_and_the_field_say_the_same() {
        let mut form = SearchForm {
            modalities: "ct; ECG".into(),
            ..Default::default()
        };
        assert!(form.has_modality("CT") && !form.has_modality("MR"));
        form.set_modality("MR", true);
        form.set_modality("CT", false);
        assert_eq!(form.modalities, "ECG, MR");
        let yesterday = Days {
            from: 1,
            until: Some(1),
        };
        form.choose_days(yesterday);
        let search = form.read(None).unwrap();
        assert!(search.date_from.is_some() && search.date_from == search.date_to);
        assert_eq!(form.relative(), Some(yesterday));
        form.to.clear();
        assert_eq!(form.relative(), None);
    }

    #[test]
    fn dates_and_modalities_are_read() {
        let mut form = SearchForm {
            from: "2026-01-31".into(),
            to: "20260201".into(),
            modalities: "ct, mr;ct  us".into(),
            ..Default::default()
        };
        let search = form.read(None).unwrap();
        assert_eq!(search.date_from.as_deref(), Some("20260131"));
        assert_eq!(search.date_to.as_deref(), Some("20260201"));
        assert_eq!(search.modalities, ["CT", "MR", "US"]);
        form.to = "2026-01-30".into();
        assert!(form.read(None).is_err());
        for wrong in ["2026", "2026-02-30", "31.1.2026", "31-1-2026", "-"] {
            assert!(read_date(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn nodes_come_back_as_they_were_typed() {
        let mut config = NodeConfig::new("Archive", "192.0.2.7", 104, "ARCHIVE");
        config.retrieve = RetrieveMethod::Move;
        config.for_send = false;
        assert_eq!(NodeForm::of(NodeId(3), &config).read(), Ok(config.clone()));
        config.tls = Some(NodeTls {
            roots: Some("ca.pem".into()),
            identity: Some(TlsIdentity {
                certificate: "c.pem".into(),
                key: "k.pem".into(),
            }),
            server_name: Some("archive.example".into()),
        });
        assert!(!NodeForm::of(NodeId(3), &config).has_options());
        config.options.send_as = SendFormat::Jpeg2000;
        config.options.answer_limit = 600;
        config.options.character_set = Some("ISO_IR 144".into());
        let mut form = NodeForm::of(NodeId(3), &config);
        assert!(form.has_options());
        assert_eq!(form.read(), Ok(config));
        for wrong in ["", "0", "3601", "1.5"] {
            form.answer = wrong.into();
            assert!(form.read().is_err());
        }
        form.answer = "120".into();
        form.key.clear();
        assert!(form.read().is_err());
        form.encrypted = false;
        assert_eq!(form.read().unwrap().tls, None);
        for wrong in ["", "0", "65536", "x"] {
            form.port = wrong.into();
            assert!(form.read().is_err());
        }
    }

    #[test]
    fn opening_to_the_network_is_always_asked() {
        let off = ListenerSettings::default();
        assert!(!off.enabled && is_here(off.address));
        let here = ListenerSettings {
            enabled: true,
            ..off.clone()
        };
        assert!(!must_ask(&off, &here));
        assert!(listener_text(&here).contains("Only programs on this computer"));
        assert!(listener_text(&here).contains("127.0.0.1, port 11112"));
        let mut form = ListenerForm::of("VIEWER", &here);
        for (reach, address) in [
            (Reach::Everywhere, ""),
            (Reach::One, "192.0.2.10"),
            (Reach::One, "::"),
            // Reaches the same as 127.0.0.1, but asking once too often does no harm.
            (Reach::One, "::ffff:127.0.0.1"),
        ] {
            form.reach = reach;
            form.address = address.into();
            let open = form.read().unwrap();
            assert!(must_ask(&off, &open) && must_ask(&here, &open));
            assert!(!must_ask(&open, &open));
            // Who is let in to search has to be agreed to as well, for itself.
            let mut asked = open.clone();
            asked.answers = true;
            assert!(must_ask(&open, &asked) && listener_text(&asked).contains("whole library"));
            asked.enabled = false;
            assert!(must_ask(&off, &asked) && must_ask(&open, &asked));
            let text = listener_text(&asked);
            assert!(text.contains("whole library") && text.contains("Nobody can send"));
            let text = listener_text(&open);
            assert!(!text.contains("whole library"));
            assert!(text.contains("Others on the network can send images"));
            assert!(text.contains("port 11112") && text.contains("not encrypted"));
            // Another port, or less protection, is another question.
            let mut other = open.clone();
            other.port += 1;
            assert!(must_ask(&open, &other));
            other = open.clone();
            other.allowed_callers = Some(vec!["A".into()]);
            assert!(must_ask(&other, &open));
            other.enabled = false;
            assert!(!must_ask(&open, &other));
        }
        form.address = "localhost".into();
        assert!(form.read().is_err());
    }

    #[test]
    fn the_listener_comes_back_as_it_was_typed() {
        let l = ListenerSettings {
            enabled: true,
            answers: true,
            address: "192.0.2.10".parse().unwrap(),
            port: 2000,
            allowed_callers: Some(vec!["CT ROOM 1".into(), "MR".into()]),
            tls: Some(ListenerTls {
                identity: TlsIdentity {
                    certificate: "c.pem".into(),
                    key: "k.pem".into(),
                },
                client_roots: Some("ca.pem".into()),
            }),
        };
        let mut form = ListenerForm::of("VIEWER", &l);
        assert_eq!(form.read(), Ok(l));
        form.certificate.clear();
        assert!(form.read().is_err());
        form.key.clear();
        assert!(form.read().is_err());
    }

    #[test]
    fn times_of_day() {
        assert_eq!(
            window("18:30", "6:05"),
            Ok(TimeWindow {
                from: 1110,
                to: 365
            })
        );
        for (from, to) in [
            ("18", "19"),
            ("24:00", "1:00"),
            ("1:60", "2:00"),
            ("1:00", "1:00"),
        ] {
            assert!(window(from, to).is_err());
        }
    }

    #[test]
    fn a_password_stays_with_its_server() {
        let mut config = NodeConfig::new("Archive", "h", 104, "ARCHIVE");
        config.retrieve = RetrieveMethod::WadoRs;
        config.web = Some(NodeWeb {
            user: "viewer".into(),
            password: Secret::new("a secret word").unwrap(),
            ..NodeWeb::new("https://one.example/dicom-web")
        });
        let form = NodeForm::of(NodeId(3), &config);
        assert_eq!(form.read(), Ok(config.clone()));
        let at = |address: &str| {
            let mut form = form.clone();
            form.web.address = address.into();
            form
        };
        // Another service of the same server.
        assert!(at("https://one.example/other").read().is_ok());
        for other in [
            "https://two.example/dicom-web",
            "https://one.example:8443/",
            "http://one.example:443/dicom-web",
        ] {
            assert!(!at(other).web.has_password(), "{other}");
            assert!(at(other).read().is_err(), "{other}");
        }
        let mut again = at("https://two.example/dicom-web");
        again.web.password = "another word".into();
        let password = again.read().unwrap().web.unwrap().password;
        assert_eq!(password.open().as_deref(), Some("another word"));

        // Without protection a login is only possible on this computer.
        let mut open = again.clone();
        (open.web.address, open.web.plain) = ("http://two.example/dicom-web".into(), true);
        assert_eq!(open.read().unwrap_err(), OPEN_LOGIN);
        open.web.address = "http://127.0.0.1:8042/dicom-web".into();
        assert!(open.read().is_ok());
        (open.web.user, open.web.password) = (String::new(), String::new());
        open.web.address = "http://two.example/dicom-web".into();
        assert!(open.read().unwrap().web.unwrap().password.is_empty());

        // Without protection only when the user says so, and that is to be seen.
        assert!(!is_plain(&NodeConfig {
            tls: Some(NodeTls::default()),
            ..config.clone()
        }));
        config.web.as_mut().unwrap().address = "http://one.example/dicom-web".into();
        config.tls = Some(NodeTls::default());
        assert!(is_plain(&config));
    }

    #[test]
    fn a_node_of_the_web_alone_needs_no_dicom() {
        let mut form = NodeForm::empty();
        form.name = "Cloud".into();
        form.retrieve = RetrieveMethod::WadoRs;
        form.for_send = false;
        form.web.query = true;
        assert!(form.read().is_err());
        form.web.address = "https://cloud.example/dicom-web".into();
        let config = form.read().unwrap();
        assert!(config.is_web_only() && !is_plain(&config));
        assert_eq!((config.host.as_str(), config.port), ("cloud.example", 443));
        // With another method the address of DICOM is needed again.
        form.retrieve = RetrieveMethod::Get;
        form.host = "cloud.example".into();
        form.ae_title = "CLOUD".into();
        assert!(form.read().unwrap().web.is_none());
    }
}
