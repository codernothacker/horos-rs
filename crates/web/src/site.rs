//! What all requests share: the library, who is logged in, and what each may see.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::spawn_blocking;
use tokio::time::timeout;
use viewer_engine::DicomSource;
use viewer_library::{
    AlbumId, DateRange, FilesHeld, Library, SeriesId, SeriesRow, StoredFile, StudyFilter, StudyId,
    StudyQuery, StudyRow,
};
use viewer_types::FrameRef;

use crate::body::Kept;
use crate::error::Result;
use crate::journal::{Journal, Line};
use crate::model::*;
use crate::parse::{Outcome, Refusal};
use crate::password::{Stored, random};
use crate::session::{Opened, Sessions, Throttle};
use crate::store::{Store, fold, lock};

/// Studies in one answer.
pub(crate) const PAGE: usize = 100;
/// How long a yes or no about a study may be used again.
const FRESH: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 5 });
/// The files of a study that somebody pages through.
const LISTS: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 30 });
const KEPT: usize = 32;
/// A log-in with each request is checked again after this time.
const BASIC: Duration = Duration::from_secs(300);
/// Longest wait for a free thread.
const QUEUE: Duration = Duration::from_secs(20);
/// Between two looks for room in memory.
const LOOK: Duration = Duration::from_millis(50);
/// Long answers at the same time, of everybody and of one account.
const LONG: usize = 8;
const LONG_OF_ONE: usize = 3;
/// Memory for answers that are being sent, and for making them, in MiB: of everybody, and of
/// one account.
const ROOM: usize = 1024;
const ROOM_OF_ONE: usize = 384;

const WRONG: Refusal = Refusal(401, "this name and password do not fit");
pub(crate) const BUSY: Refusal = Refusal(503, "too much at once; try again");
pub(crate) const NOT_THERE: Refusal = Refusal(404, "this is not there");
/// Goes out as [`NOT_THERE`], which nobody can tell apart, but is written into the access log.
pub(crate) const HIDDEN: Refusal = Refusal(404, "hidden");
pub(crate) const FAILED: Refusal = Refusal(500, "this did not work");

pub(crate) struct Site {
    pub library: Library,
    pub store: Arc<Store>,
    journal: Journal,
    /// As they are stored, and how often something about them was changed.
    accounts: Mutex<(u64, HashMap<AccountId, Account>)>,
    pub source: DicomSource,
    pub sessions: Mutex<Sessions>,
    throttle: Mutex<Throttle>,
    basic: Mutex<HashMap<[u8; 32], (AccountId, Instant)>>,
    /// Makes the keys of `basic` useless for everybody who sees the memory of it alone.
    salt: [u8; 32],
    one_basic: tokio::sync::Mutex<()>,
    hashing: Semaphore,
    work: Arc<Semaphore>,
    long: Arc<Semaphore>,
    long_of: Mutex<HashMap<AccountId, Arc<Semaphore>>>,
    room: Arc<Semaphore>,
    room_of: Mutex<HashMap<AccountId, Arc<Semaphore>>>,
    seen: Mutex<HashMap<(AccountId, StudyId), (bool, Instant)>>,
    lists: Mutex<HashMap<SeriesId, (Frames, Instant)>>,
    pub names: RwLock<Vec<String>>,
    begun: Instant,
    listeners: Arc<Listeners>,
}

/// Who wants to know what happens.
#[derive(Default)]
pub(crate) struct Listeners(Mutex<Vec<Sender<WebEvent>>>);

impl Listeners {
    pub fn emit(&self, event: WebEvent) {
        lock(&self.0).retain(|s| s.send(event).is_ok());
    }
}

type Frames = Arc<Vec<FrameRef>>;

/// A place in memory, of an account and of everybody.
pub(crate) type Room = Option<[OwnedSemaphorePermit; 2]>;

/// Leave for one long answer. To be kept until the client has all of it.
pub(crate) struct Long(#[expect(dead_code)] ([OwnedSemaphorePermit; 2], FilesHeld));

/// A whole series, by its UID: the parts that the library has made of it.
pub(crate) type SeriesOf = (String, Vec<SeriesRow>);

/// In MiB.
fn parts(bytes: u64) -> Outcome<Option<u32>> {
    match bytes >> 20 {
        0 => Ok(None),
        parts if parts > ROOM_OF_ONE as u64 => Err(Refusal(413, "this is too much at once")),
        parts => Ok(Some(parts as u32)),
    }
}

fn of_one(
    all: &Mutex<HashMap<AccountId, Arc<Semaphore>>>,
    account: AccountId,
    size: usize,
) -> Arc<Semaphore> {
    let mut all = lock(all);
    let own = all.entry(account);
    own.or_insert_with(|| Arc::new(Semaphore::new(size)))
        .clone()
}

impl Site {
    pub fn new(library: Library, store: Store) -> Result<Self> {
        let (store, listeners) = (Arc::new(store), Arc::<Listeners>::default());
        Ok(Self {
            library,
            journal: Journal::start(store.clone(), listeners.clone())?,
            store,
            accounts: Mutex::default(),
            source: DicomSource::new(true),
            sessions: Mutex::default(),
            throttle: Mutex::default(),
            basic: Mutex::default(),
            salt: random()?,
            one_basic: tokio::sync::Mutex::default(),
            hashing: Semaphore::new(2),
            work: Arc::new(Semaphore::new(4)),
            long: Arc::new(Semaphore::new(LONG)),
            long_of: Mutex::default(),
            room: Arc::new(Semaphore::new(ROOM)),
            room_of: Mutex::default(),
            seen: Mutex::default(),
            lists: Mutex::default(),
            names: RwLock::default(),
            begun: Instant::now(),
            listeners,
        })
    }

    pub fn now(&self) -> Duration {
        self.begun.elapsed()
    }

    pub fn listen(&self, sender: Sender<WebEvent>) {
        lock(&self.listeners.0).push(sender);
    }

    pub fn emit(&self, event: WebEvent) {
        self.listeners.emit(event);
    }

    /// Waits when a great many lines are not written yet.
    pub async fn log(
        &self,
        account: Option<&str>,
        from: IpAddr,
        action: Action,
        study: Option<StudyId>,
    ) {
        let account = account.map(str::to_owned);
        let line = Line {
            account,
            from,
            action,
            study,
        };
        self.journal.add(line).await;
    }

    /// After something about an account was changed.
    pub fn forget(&self, account: AccountId) {
        lock(&self.sessions).close_all_of(account);
        self.forget_all();
    }

    pub fn forget_all(&self) {
        let mut accounts = lock(&self.accounts);
        accounts.0 += 1;
        accounts.1.clear();
        drop(accounts);
        lock(&self.basic).clear();
        lock(&self.seen).clear();
    }

    /// `Err` with the account of this name, if there is one.
    async fn verify(
        self: &Arc<Self>,
        name: &str,
        password: &str,
    ) -> Outcome<Result<(Account, Stored), Option<String>>> {
        let permit = timeout(QUEUE, self.hashing.acquire()).await;
        let _permit = permit.map_err(|_| BUSY)?.map_err(|_| BUSY)?;
        let (site, name, password) = (self.clone(), name.to_owned(), password.to_owned());
        let checked = spawn_blocking(move || {
            let found = site.store.by_name(&name).map_err(|_| FAILED)?;
            let (account, stored) = match found {
                Some((account, stored)) => (Some(account), stored),
                None => (None, Stored::nobody()),
            };
            let good = stored.matches(&password);
            Ok(match account {
                Some(account) if good => Ok((account, stored)),
                other => Err(other.map(|a| a.name)),
            })
        });
        checked.await.map_err(|_| FAILED)?
    }

    /// Whether the password that was checked still is the one of the account. Checking takes a
    /// while. To be asked while holding the lock that [`Self::forget`] needs.
    fn is_still(&self, account: AccountId, stored: &Stored) -> bool {
        let now = self.store.secret(account).ok().flatten();
        now.is_some_and(|now| now.salt == stored.salt && now.hash == stored.hash)
    }

    /// A change of an account counts at once, see [`Self::forget`].
    pub async fn account(self: &Arc<Self>, id: AccountId) -> Option<Account> {
        let changes = {
            let accounts = lock(&self.accounts);
            if let Some(known) = accounts.1.get(&id) {
                return Some(known.clone());
            }
            accounts.0
        };
        let site = self.clone();
        let read = spawn_blocking(move || site.store.account(id).ok().flatten());
        let account = read.await.ok().flatten()?;
        let mut accounts = lock(&self.accounts);
        // It may have been changed while it was read.
        if accounts.0 == changes {
            accounts.1.insert(id, account.clone());
        }
        Some(account)
    }

    /// A session of the pages after a log-in, unless the password was changed meanwhile.
    pub async fn open_session(
        self: &Arc<Self>,
        account: AccountId,
        stored: Stored,
        old: Option<String>,
    ) -> Outcome<Opened> {
        let site = self.clone();
        let open = spawn_blocking(move || {
            let mut sessions = lock(&site.sessions);
            // Always a new one, so that nobody can have prepared it.
            if let Some(old) = old {
                sessions.close(&old);
            }
            if !site.is_still(account, &stored) {
                return Err(WRONG);
            }
            sessions.open(account, site.now()).map_err(|_| FAILED)
        });
        open.await.map_err(|_| FAILED)?
    }

    /// With name and password. `Err` with how long to wait where somebody has guessed.
    pub async fn log_in(
        self: &Arc<Self>,
        name: &str,
        password: &str,
        from: IpAddr,
    ) -> Outcome<Result<(Account, Stored), Duration>> {
        // Whoever sends a very long name does not get to fill the memory with it.
        let short: String = fold(name).chars().take(64).collect();
        let attempt = lock(&self.throttle).attempt(&short, from, self.now());
        if let Err(wait) = attempt {
            self.journal.held(from);
            return Ok(Err(wait));
        }
        match self.verify(name, password).await? {
            Ok(found) => {
                lock(&self.throttle).succeeded(&short, from, self.now());
                Ok(Ok(found))
            }
            Err(known) => {
                let known = known.as_deref();
                self.log(known, from, Action::LogInFailed, None).await;
                Err(WRONG)
            }
        }
    }

    /// Of a request that brings name and password itself, as other programs do.
    pub async fn basic(
        self: &Arc<Self>,
        name: &str,
        password: &str,
        from: IpAddr,
    ) -> Outcome<Result<Account, Duration>> {
        let mut key = Sha256::new();
        for part in [&self.salt[..], &(name.len() as u64).to_le_bytes()] {
            key.update(part);
        }
        key.update(name.as_bytes());
        key.update(password.as_bytes());
        let key: [u8; 32] = key.finalize().into();
        // One after the other: programs send many requests at once, which would otherwise all
        // count as attempts.
        let one = timeout(QUEUE, self.one_basic.lock()).await;
        let _one = one.map_err(|_| BUSY)?;
        let known = lock(&self.basic).get(&key).copied();
        if let Some((id, _)) = known.filter(|(_, since)| since.elapsed() < BASIC)
            && let Some(account) = self.account(id).await
        {
            return Ok(Ok(account));
        }
        let (account, stored) = match self.log_in(name, password, from).await? {
            Ok(found) => found,
            Err(wait) => return Ok(Err(wait)),
        };
        let (site, id) = (self.clone(), account.id);
        let kept = spawn_blocking(move || {
            let mut all = lock(&site.basic);
            all.retain(|_, (_, since)| since.elapsed() < BASIC);
            let still = site.is_still(id, &stored);
            still.then(|| all.insert(key, (id, Instant::now())));
            still
        });
        if !kept.await.map_err(|_| FAILED)? {
            return Err(WRONG);
        }
        let name = Some(account.name.as_str());
        self.log(name, from, Action::LogIn, None).await;
        Ok(Ok(account))
    }

    /// Runs `work` on a thread, not too many at the same time.
    pub async fn on_thread<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Outcome<T> + Send + 'static,
    ) -> Outcome<T> {
        let permit = Self::permit(&self.work).await?;
        let site = self.clone();
        let done = spawn_blocking(move || {
            let _permit = permit;
            work(&site)
        });
        // Also when it has panicked, about a file that nobody can read.
        done.await.unwrap_or(Err(FAILED))
    }

    /// Waits until this account may have another long answer.
    pub async fn long(&self, account: AccountId) -> Outcome<Long> {
        let own = of_one(&self.long_of, account, LONG_OF_ONE);
        // First its own, so that nobody waits here with one that others could use.
        let own = Self::permit(&own).await?;
        let held = self.library.hold_files();
        Ok(Long(([own, Self::permit(&self.long).await?], held)))
    }

    async fn permit(from: &Arc<Semaphore>) -> Outcome<OwnedSemaphorePermit> {
        let permit = timeout(QUEUE, from.clone().acquire_owned()).await;
        permit.map_err(|_| BUSY)?.map_err(|_| BUSY)
    }

    // From here on for threads.

    /// Room in memory, if there is some now: whoever waited for it here would hold a thread
    /// that others need. Small things do not count.
    pub fn room(&self, account: AccountId, bytes: u64) -> Outcome<Room> {
        let Some(parts) = parts(bytes)? else {
            return Ok(None);
        };
        let own = of_one(&self.room_of, account, ROOM_OF_ONE);
        let own = own.try_acquire_many_owned(parts).map_err(|_| BUSY)?;
        let all = self.room.clone().try_acquire_many_owned(parts);
        Ok(Some([own, all.map_err(|_| BUSY)?]))
    }

    /// As [`Self::room`], for the thread of a long answer, which can wait: there are few of
    /// them, and they have threads of their own.
    pub fn wait_for_room(&self, account: AccountId, bytes: u64) -> Outcome<Room> {
        let since = Instant::now();
        loop {
            match self.room(account, bytes) {
                Err(BUSY) if since.elapsed() < QUEUE => std::thread::sleep(LOOK),
                room => return room,
            }
        }
    }

    /// Counts these bytes until the client has them.
    pub fn keep(&self, account: AccountId, bytes: Vec<u8>) -> Outcome<Kept> {
        let room = self.room(account, bytes.len() as u64)?;
        Ok(Kept {
            bytes: bytes.into(),
            room,
        })
    }

    fn page(
        &self,
        account: &Account,
        filter: &StudyFilter,
        first: usize,
    ) -> Outcome<Vec<StudyRow>> {
        let ask = |album: Option<AlbumId>| {
            let query = StudyQuery {
                filter: filter.clone(),
                album,
                limit: Some(first as u32),
                // See `Self::study`.
                separate: true,
                ..StudyQuery::default()
            };
            match self.library.studies(&query) {
                Ok(page) => Ok(page.rows),
                // An album that was deleted allows nothing.
                Err(viewer_library::Error::NotFound(_)) if album.is_some() => Ok(Vec::new()),
                Err(_) => Err(FAILED),
            }
        };
        let Some(albums) = &account.albums else {
            return ask(None);
        };
        let mut out: Vec<StudyRow> = Vec::new();
        for album in albums {
            out.extend(ask(Some(*album))?);
        }
        let when = |r: &StudyRow| (r.study_date.clone(), r.study_time.clone(), r.id);
        out.sort_by_cached_key(|r| std::cmp::Reverse(when(r)));
        out.dedup_by_key(|r| r.id);
        out.truncate(first);
        Ok(out)
    }

    /// Those of the studies that the account may see, the latest first, for which `also` holds,
    /// and whether there are more.
    pub fn studies(
        &self,
        account: &Account,
        filter: &StudyFilter,
        offset: usize,
        limit: usize,
        also: Option<&dyn Fn(&StudyRow) -> bool>,
    ) -> Outcome<(Vec<StudyRow>, bool)> {
        /// Rows that are looked at for conditions that the library does not know.
        const MOST: usize = 20_000;
        let wanted = offset.saturating_add(limit).saturating_add(1);
        if wanted > MOST {
            return Err(Refusal(400, "this is too far down the list"));
        }
        let mut first = wanted;
        loop {
            let rows = self.page(account, filter, first)?;
            let whole = rows.len() < first;
            let mut rows: Vec<StudyRow> = match also {
                Some(also) => rows.into_iter().filter(also).collect(),
                None => rows,
            };
            if rows.len() >= wanted || whole || first >= MOST {
                let more = rows.len() >= wanted || !whole;
                rows.truncate(offset + limit);
                rows.drain(..offset.min(rows.len()));
                return Ok((rows, more));
            }
            first = (first * 4).min(MOST);
        }
    }

    pub fn may_see(&self, account: &Account, study: &StudyRow) -> Outcome<bool> {
        if account.albums.is_none() {
            return Ok(true);
        }
        let key = (account.id, study.id);
        if let Some((may, since)) = lock(&self.seen).get(&key)
            && since.elapsed() < FRESH
        {
            return Ok(*may);
        }
        // Only to have less to look through.
        let mut filter = StudyFilter::default();
        if study.study_date.is_empty() {
            filter.patient_id = study.patient_id.clone();
        } else {
            let day = Some(study.study_date.clone());
            filter.study_date = Some(DateRange::Between {
                from: day.clone(),
                to: day,
            });
        }
        let rows = self.page(account, &filter, u32::MAX as usize)?;
        let may = rows.iter().any(|r| r.id == study.id);
        let mut seen = lock(&self.seen);
        seen.retain(|_, (_, since)| since.elapsed() < FRESH);
        seen.insert(key, (may, Instant::now()));
        Ok(may)
    }

    /// The answer is the same for a study that is not there and one that is not allowed.
    ///
    /// Here every study stands for itself, also when the user has merged it into another one:
    /// that one can be in an album of the account while this one is not, and they can be of
    /// different patients.
    pub fn study(&self, account: &Account, id: i64) -> Outcome<StudyRow> {
        let row = self.library.separate_study(StudyId(id));
        let row = row.map_err(|_| FAILED)?.ok_or(NOT_THERE)?;
        self.may_see(account, &row)?.then_some(row).ok_or(HIDDEN)
    }

    /// Several patients can have the same UID.
    pub fn studies_by_uid(&self, account: &Account, uid: &str) -> Outcome<Vec<StudyRow>> {
        let rows = self.library.studies_by_study_instance_uid(uid);
        let rows = rows.map_err(|_| FAILED)?;
        let hidden = !rows.is_empty();
        let mut out = Vec::new();
        for row in rows {
            let row = self.library.separate_study(row.id);
            let row = row.map_err(|_| FAILED)?.ok_or(NOT_THERE)?;
            if self.may_see(account, &row)? {
                out.push(row);
            }
        }
        match out.is_empty() {
            true if hidden => Err(HIDDEN),
            true => Err(NOT_THERE),
            false => Ok(out),
        }
    }

    /// The study that a path or a query of a request names, for the access log.
    pub fn named(&self, path: &[String], query: &[(String, String)]) -> Option<StudyId> {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let uid = match path[..] {
            ["api", _, study, ..] => {
                let study = StudyId(study.parse().ok()?);
                return self.library.separate_study(study).ok()?.map(|r| r.id);
            }
            ["dicom-web", _, uid, ..] => uid,
            _ => &query.iter().find(|q| q.0 == "studyUID")?.1,
        };
        let rows = self.library.studies_by_study_instance_uid(uid);
        rows.ok()?.first().map(|r| r.id)
    }

    pub fn series(&self, study: StudyId) -> Outcome<Vec<SeriesRow>> {
        let mut rows = self.library.series(study).map_err(|_| FAILED)?;
        rows.retain(|r| r.merged_from.is_none());
        Ok(rows)
    }

    /// Without those of studies that were merged into it.
    pub fn files(&self, study: StudyId) -> Outcome<Vec<StoredFile>> {
        let mut files = self.library.study_files(study).map_err(|_| FAILED)?;
        files.retain(|f| f.study == study);
        Ok(files)
    }

    /// With the parts of a series together again.
    pub fn series_by_uid(&self, study: StudyId) -> Outcome<Vec<SeriesOf>> {
        let mut out: Vec<SeriesOf> = Vec::new();
        for row in self.series(study)? {
            for uid in &row.series_instance_uids {
                match out.iter_mut().find(|(u, _)| u == uid) {
                    Some((_, rows)) => rows.push(row.clone()),
                    None => out.push((uid.clone(), vec![row.clone()])),
                }
            }
        }
        Ok(out)
    }

    /// `series` has to be one of the study, which the account may see.
    pub fn frames(&self, account: &Account, study: i64, series: i64) -> Outcome<Frames> {
        let study = self.study(account, study)?;
        let series = SeriesId(series);
        if !self.series(study.id)?.iter().any(|s| s.id == series) {
            return Err(NOT_THERE);
        }
        if let Some((list, since)) = lock(&self.lists).get(&series)
            && since.elapsed() < LISTS
        {
            return Ok(list.clone());
        }
        let list = self.library.frames(series).map_err(|_| FAILED)?;
        let list = Arc::new(list);
        let mut lists = lock(&self.lists);
        lists.retain(|_, (_, since)| since.elapsed() < LISTS);
        if lists.len() >= KEPT {
            lists.clear();
        }
        lists.insert(series, (list.clone(), Instant::now()));
        Ok(list)
    }

    /// Files have got new places since the list was made.
    pub fn forget_frames(&self, series: i64) {
        lock(&self.lists).remove(&SeriesId(series));
    }

    pub fn root(&self) -> &Path {
        self.library.root()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(dir: &Path) -> Arc<Site> {
        let library = Library::open(dir.join("library")).unwrap();
        Arc::new(Site::new(library, Store::open(dir).unwrap()).unwrap())
    }

    #[tokio::test]
    async fn a_password_that_was_changed_while_it_was_checked_opens_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let site = site(dir.path());
        let config = AccountConfig {
            name: "a".into(),
            albums: None,
            files: true,
        };
        let old = "quiet river 42 stones";
        let id = site
            .store
            .add_account(&config, &Stored::new(old).unwrap())
            .unwrap();
        let checked = site.verify("a", old).await.unwrap().unwrap().1;
        let same = site.verify("a", old).await.unwrap().unwrap().1;
        assert!(site.open_session(id, same, None).await.is_ok());
        let new = Stored::new("another river 43 stones").unwrap();
        site.store.set_password(id, &new).unwrap();
        site.forget(id);
        assert!(site.open_session(id, checked, None).await.is_err());
        assert_eq!(lock(&site.sessions).count(site.now()), 0);
    }

    /// Nobody waits for memory on a thread that others need, and one account cannot have it all.
    #[tokio::test]
    async fn memory_is_shared_out() {
        const MIB: u64 = 1 << 20;
        let dir = tempfile::tempdir().unwrap();
        let site = site(dir.path());
        let (one, two, three) = (AccountId(1), AccountId(2), AccountId(3));
        let most = ROOM_OF_ONE as u64 * MIB;
        assert_eq!(site.room(one, most + MIB).unwrap_err().0, 413);
        assert!(site.room(one, 1000).unwrap().is_none());
        let since = Instant::now();
        let all = site.room(one, most).unwrap();
        assert_eq!(site.room(one, MIB).unwrap_err(), BUSY);
        assert!(since.elapsed() < QUEUE / 2);
        // The others still can work.
        let other = site.room(two, most).unwrap();
        assert!(site.room(three, 100 * MIB).unwrap().is_some());
        assert_eq!(site.room(three, most).unwrap_err(), BUSY);
        let (own, waits) = (site.clone(), Instant::now());
        let waiting = std::thread::spawn(move || own.wait_for_room(AccountId(1), MIB).is_ok());
        drop(all);
        assert!(waiting.join().unwrap() && waits.elapsed() < QUEUE);
        drop(other);
        assert_eq!(site.room.available_permits(), ROOM);
    }

    /// The account is read from the file once, and again after a change.
    #[tokio::test]
    async fn a_change_of_an_account_counts_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let site = site(dir.path());
        let mut config = AccountConfig {
            name: "a".into(),
            albums: None,
            files: true,
        };
        let password = Stored::new("quiet river 42 stones").unwrap();
        let id = site.store.add_account(&config, &password).unwrap();
        assert!(site.account(id).await.unwrap().files);
        config.files = false;
        site.store.update_account(id, &config).unwrap();
        site.forget(id);
        assert!(!site.account(id).await.unwrap().files);
        site.store.remove_account(id).unwrap();
        site.forget(id);
        assert!(site.account(id).await.is_none());
    }
}
