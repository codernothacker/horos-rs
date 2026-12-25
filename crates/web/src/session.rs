//! Who is logged in, and who has failed to log in too often. In memory only: a restart of the
//! program logs everybody out. The time is given, so that tests do not have to wait.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::model::AccountId;
use crate::password::random;

/// Without a request for so long, a session ends.
pub const IDLE: Duration = Duration::from_secs(30 * 60);
/// And in any case after this.
pub const LONGEST: Duration = Duration::from_secs(12 * 3600);
/// Of one account. The oldest one ends for a new one.
const EACH: usize = 10;
const TICKET: Duration = Duration::from_secs(60);
/// Of one session. The oldest one is void for a new one.
const TICKETS: usize = 10;

type Key = [u8; 32];

fn key(text: &str) -> Key {
    Sha256::digest(text.as_bytes()).into()
}

pub(crate) fn token() -> Result<String> {
    let bytes: [u8; 32] = random()?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

struct Session {
    account: AccountId,
    /// Of the token that every request has in a header. Another site, or another program on
    /// another port of this computer, may get the browser to send the cookie, but not this.
    proof: Key,
    begun: Duration,
    seen: Duration,
}

/// Only hashes of the tokens are kept, so looking one up tells nothing by its time.
#[derive(Default)]
pub(crate) struct Sessions {
    all: HashMap<Key, Session>,
    tickets: HashMap<Key, (Key, i64, Duration)>,
}

/// What a browser gets.
pub(crate) struct Opened {
    pub cookie: String,
    pub proof: String,
}

impl Sessions {
    fn clean(&mut self, now: Duration) {
        self.all
            .retain(|_, s| now < s.seen + IDLE && now < s.begun + LONGEST);
        let all = &self.all;
        self.tickets
            .retain(|_, (session, _, until)| now < *until && all.contains_key(session));
    }

    pub fn open(&mut self, account: AccountId, now: Duration) -> Result<Opened> {
        self.clean(now);
        let own = |s: &(&Key, &Session)| s.1.account == account;
        if self.all.iter().filter(own).count() >= EACH {
            let oldest = self.all.iter().filter(own).min_by_key(|(_, s)| s.seen);
            if let Some(oldest) = oldest.map(|(k, _)| *k) {
                self.all.remove(&oldest);
            }
        }
        let opened = Opened {
            cookie: token()?,
            proof: token()?,
        };
        let session = Session {
            account,
            proof: key(&opened.proof),
            begun: now,
            seen: now,
        };
        self.all.insert(key(&opened.cookie), session);
        Ok(opened)
    }

    /// Whose session it is. Without the proof there is none.
    pub fn account(&mut self, cookie: &str, proof: &str, now: Duration) -> Option<AccountId> {
        self.clean(now);
        let session = self.all.get_mut(&key(cookie))?;
        if session.proof != key(proof) {
            return None;
        }
        session.seen = now;
        Some(session.account)
    }

    /// Until the session ends, however much it is used.
    pub fn left(&mut self, cookie: &str, now: Duration) -> Duration {
        let session = self.all.get(&key(cookie));
        session.map_or(Duration::ZERO, |s| (s.begun + LONGEST).saturating_sub(now))
    }

    pub fn close(&mut self, cookie: &str) {
        self.all.remove(&key(cookie));
    }

    pub fn close_all_of(&mut self, account: AccountId) {
        self.all.retain(|_, s| s.account != account);
    }

    pub fn close_all(&mut self) {
        self.all.clear();
        self.tickets.clear();
    }

    pub fn count(&mut self, now: Duration) -> usize {
        self.clean(now);
        self.all.len()
    }

    /// For one download, which a browser starts without the header.
    pub fn ticket(&mut self, cookie: &str, study: i64, now: Duration) -> Result<Option<String>> {
        self.clean(now);
        let session = key(cookie);
        if !self.all.contains_key(&session) {
            return Ok(None);
        }
        let own = || self.tickets.iter().filter(|(_, t)| t.0 == session);
        if own().count() >= TICKETS {
            let oldest = own().min_by_key(|(_, t)| t.2).map(|(k, _)| *k);
            oldest.and_then(|k| self.tickets.remove(&k));
        }
        let ticket = token()?;
        self.tickets
            .insert(key(&ticket), (session, study, now + TICKET));
        Ok(Some(ticket))
    }

    /// It works once, and only with the cookie of the session that asked for it.
    pub fn take_ticket(
        &mut self,
        cookie: &str,
        ticket: &str,
        now: Duration,
    ) -> Option<(AccountId, i64)> {
        self.clean(now);
        let (session, study, _) = self.tickets.remove(&key(ticket))?;
        if session != key(cookie) {
            return None;
        }
        Some((self.all.get(&session)?.account, study))
    }
}

/// Failures are forgotten after this time without another one.
const FORGET: Duration = Duration::from_secs(3600);
const ENTRIES: usize = 4096;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Who {
    /// A name from an address.
    Both(String, IpAddr),
    Address(IpAddr),
    Name(String),
}

impl Who {
    /// So many failures are free, and the longest pause after them. The pause for a name is
    /// short, so that nobody can lock somebody else out.
    fn terms(&self) -> (u32, u64) {
        match self {
            Self::Both(..) => (3, 900),
            Self::Address(_) => (10, 900),
            Self::Name(_) => (20, 30),
        }
    }
}

/// Makes guessing slow.
#[derive(Default)]
pub(crate) struct Throttle {
    failures: HashMap<Who, (u32, Duration)>,
    /// From where an account has logged in, and when. Failures of others do not hold it back
    /// there.
    good: HashMap<(String, IpAddr), Duration>,
}

/// All addresses of one network count as one for IPv6, as everybody has very many there.
fn network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => {
            let mut parts = v6.segments();
            parts[4..].fill(0);
            IpAddr::from(parts)
        }
        v4 => v4,
    }
}

fn pause(who: &Who, failures: u32) -> Duration {
    let (free, longest) = who.terms();
    if failures < free {
        return Duration::ZERO;
    }
    let doubled = 5u64.saturating_mul(1 << (failures - free).min(20));
    Duration::from_secs(doubled.min(longest))
}

impl Throttle {
    fn of(name: &str, address: IpAddr) -> [Who; 3] {
        let (name, address) = (name.to_owned(), network(address));
        [
            Who::Both(name.clone(), address),
            Who::Address(address),
            Who::Name(name),
        ]
    }

    /// Counts as a failure at once, so that many attempts at the same time do not help. Take it
    /// back with [`Self::succeeded`]. `Err` with the time to wait.
    pub fn attempt(&mut self, name: &str, address: IpAddr, now: Duration) -> Result<(), Duration> {
        self.failures.retain(|_, (_, last)| now < *last + FORGET);
        let all = Self::of(name, address);
        let known = self.good.contains_key(&(name.to_owned(), network(address)));
        let counts = |who: &&Who| !(known && matches!(who, Who::Name(_)));
        let wait = all.iter().filter(counts).filter_map(|who| {
            let (failures, last) = self.failures.get(who)?;
            (*last + pause(who, *failures)).checked_sub(now)
        });
        if let Some(wait) = wait.max().filter(|w| !w.is_zero()) {
            return Err(wait);
        }
        for who in all {
            if self.failures.len() >= ENTRIES && !self.failures.contains_key(&who) {
                let oldest = self.failures.iter().min_by_key(|(_, (_, last))| *last);
                if let Some(oldest) = oldest.map(|(k, _)| k.clone()) {
                    self.failures.remove(&oldest);
                }
            }
            let entry = self.failures.entry(who).or_insert((0, now));
            *entry = (entry.0.saturating_add(1), now);
        }
        Ok(())
    }

    /// The failures of others with this name, or of other names from there, still count.
    pub fn succeeded(&mut self, name: &str, address: IpAddr, now: Duration) {
        if self.good.len() >= ENTRIES {
            let oldest = self.good.iter().min_by_key(|(_, last)| **last);
            let oldest = oldest.map(|(k, _)| k.clone());
            oldest.and_then(|k| self.good.remove(&k));
        }
        self.good.insert((name.to_owned(), network(address)), now);
        let [both, address, name] = Self::of(name, address);
        self.failures.remove(&both);
        for who in [address, name] {
            if let Some((failures, _)) = self.failures.get_mut(&who) {
                *failures = failures.saturating_sub(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(1000 + seconds)
    }

    #[test]
    fn a_session_needs_both_secrets_and_ends() {
        let mut all = Sessions::default();
        let one = all.open(AccountId(1), at(0)).unwrap();
        let two = all.open(AccountId(2), at(0)).unwrap();
        assert_eq!((one.cookie.len(), one.proof.len()), (64, 64));
        assert_eq!(
            all.account(&one.cookie, &one.proof, at(1)),
            Some(AccountId(1))
        );
        for (cookie, proof) in [
            (&one.cookie, &two.proof),
            (&one.cookie, &String::new()),
            (&one.proof, &one.cookie),
            (&String::new(), &String::new()),
        ] {
            assert_eq!(all.account(cookie, proof, at(1)), None);
        }
        // Used in between, it lives on; the other one does not.
        assert!(all.account(&one.cookie, &one.proof, at(1700)).is_some());
        assert!(all.account(&two.cookie, &two.proof, at(1801)).is_none());
        for n in 1..=24 {
            let used = all.account(&one.cookie, &one.proof, at(n * 1790));
            assert_eq!(used.is_some(), n * 1790 < 12 * 3600, "{n}");
        }
        assert_eq!(all.count(at(13 * 3600)), 0);
    }

    #[test]
    fn closing_ends_a_session_and_its_tickets() {
        let mut all = Sessions::default();
        let one = all.open(AccountId(1), at(0)).unwrap();
        let two = all.open(AccountId(1), at(0)).unwrap();
        let ticket = |all: &mut Sessions, s: &Opened| all.ticket(&s.cookie, 5, at(1)).unwrap();
        let first = ticket(&mut all, &one).unwrap();
        // Not with another session, and then it is used up.
        assert_eq!(all.take_ticket(&two.cookie, &first, at(2)), None);
        assert_eq!(all.take_ticket(&one.cookie, &first, at(2)), None);
        let good = ticket(&mut all, &one).unwrap();
        assert_eq!(
            all.take_ticket(&one.cookie, &good, at(2)),
            Some((AccountId(1), 5))
        );
        assert_eq!(all.take_ticket(&one.cookie, &good, at(2)), None);
        let late = ticket(&mut all, &one).unwrap();
        assert_eq!(all.take_ticket(&one.cookie, &late, at(62)), None);
        let orphan = ticket(&mut all, &one).unwrap();
        all.close(&one.cookie);
        assert_eq!(all.take_ticket(&one.cookie, &orphan, at(3)), None);
        assert!(ticket(&mut all, &one).is_none());
        all.close_all_of(AccountId(1));
        assert_eq!(all.account(&two.cookie, &two.proof, at(3)), None);
    }

    #[test]
    fn a_session_uses_up_only_its_own_tickets() {
        let mut all = Sessions::default();
        let one = all.open(AccountId(1), at(0)).unwrap();
        let two = all.open(AccountId(2), at(0)).unwrap();
        let good = all.ticket(&two.cookie, 5, at(0)).unwrap().unwrap();
        let many: Vec<String> = (0..200)
            .map(|n| all.ticket(&one.cookie, n, at(1)).unwrap().unwrap())
            .collect();
        assert_eq!(all.tickets.len(), 11);
        assert_eq!(
            all.take_ticket(&two.cookie, &good, at(2)),
            Some((AccountId(2), 5))
        );
        let left = |t: &&String| all.tickets.contains_key(&key(t));
        assert_eq!(many.iter().filter(left).count(), 10);
    }

    #[test]
    fn an_account_has_ten_sessions_at_most() {
        let mut all = Sessions::default();
        let opened: Vec<Opened> = (0..12)
            .map(|n| all.open(AccountId(1), at(n)).unwrap())
            .collect();
        assert_eq!(all.count(at(20)), 10);
        let alive =
            |s: &Opened, all: &mut Sessions| all.account(&s.cookie, &s.proof, at(20)).is_some();
        assert!(!alive(&opened[1], &mut all) && alive(&opened[2], &mut all));
    }

    #[test]
    fn guessing_gets_slower() {
        let mut t = Throttle::default();
        for _ in 0..3 {
            assert_eq!(t.attempt("doe", HOME, at(0)), Ok(()));
        }
        assert_eq!(t.attempt("doe", HOME, at(0)), Err(Duration::from_secs(5)));
        assert_eq!(t.attempt("doe", HOME, at(5)), Ok(()));
        assert_eq!(t.attempt("doe", HOME, at(5)), Err(Duration::from_secs(10)));
        // How many can be tried in a day: 3 free ones, and the pauses go up to 15 minutes.
        let mut tried = 0;
        for second in 100..86_500 {
            tried += u32::from(t.attempt("doe", HOME, at(second)).is_ok());
        }
        assert!((90..110).contains(&tried), "{tried}");
        // Somebody else at another place can still log in, soon at least.
        let other = IpAddr::from([192, 0, 2, 7]);
        assert!(t.attempt("doe", other, at(86_500 + 30)).is_ok());
        t.succeeded("doe", other, at(86_530));
    }

    #[test]
    fn many_names_from_one_address_and_many_addresses_for_one_name() {
        let mut t = Throttle::default();
        let tried = (0..100).filter(|n| t.attempt(&format!("n{n}"), HOME, at(0)).is_ok());
        assert_eq!(tried.count(), 10);
        let mut t = Throttle::default();
        let from = |n: u8| IpAddr::from([198, 51, 100, n]);
        let tried = (0..100).filter(|n| t.attempt("doe", from(*n), at(0)).is_ok());
        assert_eq!(tried.count(), 20);
        // Where it was right before, it still works, however often others fail elsewhere.
        let mut t = Throttle::default();
        assert!(t.attempt("doe", HOME, at(0)).is_ok());
        t.succeeded("doe", HOME, at(0));
        for n in 0..100 {
            let _ = t.attempt("doe", from(n), at(1));
        }
        assert!(t.attempt("doe", from(200), at(1)).is_err());
        assert!(t.attempt("doe", HOME, at(1)).is_ok());
        // The addresses that one computer can choose from count as one.
        let mut t = Throttle::default();
        let near = |n: u16| IpAddr::from([0x2001, 0xdb8, 1, 2, n, 9, 9, n]);
        let tried = (0..100).filter(|n| t.attempt("doe", near(*n), at(0)).is_ok());
        assert_eq!(tried.count(), 3);
        assert_eq!(
            network("::ffff:192.0.2.1".parse().unwrap()).to_string(),
            "192.0.2.1"
        );
    }

    #[test]
    fn success_takes_the_failure_back_and_memory_is_limited() {
        let mut t = Throttle::default();
        for n in 0..100 {
            assert!(t.attempt("doe", HOME, at(n)).is_ok());
            t.succeeded("doe", HOME, at(n));
        }
        for n in 0..5000u32 {
            let from = IpAddr::from([10, (n >> 8) as u8, n as u8, 1]);
            let _ = t.attempt(&format!("n{n}"), from, at(200));
        }
        assert!(t.failures.len() <= ENTRIES);
    }
}
