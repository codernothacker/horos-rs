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
    AlbumId, DateRange, Library, SeriesId, SeriesRow, StudyFilter, StudyId, StudyQuery, StudyRow,
};
use viewer_types::FrameRef;

use crate::error::Result;
use crate::model::*;
use crate::parse::{Outcome, Refusal};
use crate::password::{Stored, random};
use crate::session::{Sessions, Throttle};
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

pub(crate) const BUSY: Refusal = Refusal(503, "too much at once; try again");
pub(crate) const NOT_THERE: Refusal = Refusal(404, "this is not there");
pub(crate) const FAILED: Refusal = Refusal(500, "this did not work");

pub(crate) struct Site {
    pub library: Library,
    pub store: Store,
    pub source: DicomSource,
    pub sessions: Mutex<Sessions>,
    throttle: Mutex<Throttle>,
    basic: Mutex<HashMap<[u8; 32], (AccountId, Instant)>>,
    /// Makes the keys of `basic` useless for everybody who sees the memory of it alone.
    salt: [u8; 32],
    one_basic: tokio::sync::Mutex<()>,
    hashing: Semaphore,
    pub work: Arc<Semaphore>,
    pub long_work: Arc<Semaphore>,
    seen: Mutex<HashMap<(AccountId, StudyId), (bool, Instant)>>,
    lists: Mutex<HashMap<SeriesId, (Frames, Instant)>>,
    pub names: RwLock<Vec<String>>,
    begun: Instant,
    events: Mutex<Vec<Sender<WebEvent>>>,
}

type Frames = Arc<Vec<FrameRef>>;

/// A whole series, by its UID: the parts that the library has made of it.
pub(crate) type SeriesOf = (String, Vec<SeriesRow>);

impl Site {
    pub fn new(library: Library, store: Store) -> Result<Self> {
        Ok(Self {
            library,
            store,
            source: DicomSource::new(true),
            sessions: Mutex::default(),
            throttle: Mutex::default(),
            basic: Mutex::default(),
            salt: random()?,
            one_basic: tokio::sync::Mutex::default(),
            hashing: Semaphore::new(2),
            work: Arc::new(Semaphore::new(4)),
            long_work: Arc::new(Semaphore::new(3)),
            seen: Mutex::default(),
            lists: Mutex::default(),
            names: RwLock::default(),
            begun: Instant::now(),
            events: Mutex::default(),
        })
    }

    pub fn now(&self) -> Duration {
        self.begun.elapsed()
    }

    pub fn listen(&self, sender: Sender<WebEvent>) {
        lock(&self.events).push(sender);
    }

    pub fn emit(&self, event: WebEvent) {
        lock(&self.events).retain(|s| s.send(event).is_ok());
    }

    /// Fails quietly: the log must never stop the work, and there is no room for it when the
    /// disk is full.
    pub fn log(&self, account: Option<&str>, from: IpAddr, action: Action, study: Option<StudyId>) {
        let from = from.to_canonical().to_string();
        match self.store.log(account, &from, action, study) {
            Ok(_) => self.emit(WebEvent::Access),
            Err(e) => tracing::warn!("could not write the access log: {e}"),
        }
    }

    /// After something about an account was changed.
    pub fn forget(&self, account: AccountId) {
        lock(&self.sessions).close_all_of(account);
        self.forget_all();
    }

    pub fn forget_all(&self) {
        lock(&self.basic).clear();
        lock(&self.seen).clear();
    }

    async fn verify(self: &Arc<Self>, name: &str, password: &str) -> Outcome<Option<Account>> {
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
            Ok(account.filter(|_| good))
        });
        checked.await.map_err(|_| FAILED)?
    }

    /// With name and password. `Err` with how long to wait where somebody has guessed.
    pub async fn log_in(
        self: &Arc<Self>,
        name: &str,
        password: &str,
        from: IpAddr,
    ) -> Outcome<Result<Account, Duration>> {
        // Whoever sends a very long name does not get to fill the memory with it.
        let short: String = fold(name).chars().take(64).collect();
        let attempt = lock(&self.throttle).attempt(&short, from, self.now());
        if let Err(wait) = attempt {
            self.log(None, from, Action::LogInHeld, None);
            return Ok(Err(wait));
        }
        match self.verify(name, password).await? {
            Some(account) => {
                lock(&self.throttle).succeeded(&short, from);
                Ok(Ok(account))
            }
            None => {
                let known = self.store.by_name(name).ok().flatten();
                let known = known.map(|(a, _)| a.name);
                self.log(known.as_deref(), from, Action::LogInFailed, None);
                Err(Refusal(401, "this name and password do not fit"))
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
            && let Some(account) = self.store.account(id).map_err(|_| FAILED)?
        {
            return Ok(Ok(account));
        }
        let account = match self.log_in(name, password, from).await? {
            Ok(account) => account,
            Err(wait) => return Ok(Err(wait)),
        };
        let mut all = lock(&self.basic);
        all.retain(|_, (_, since)| since.elapsed() < BASIC);
        all.insert(key, (account.id, Instant::now()));
        drop(all);
        self.log(Some(&account.name), from, Action::LogIn, None);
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

    pub async fn permit(from: &Arc<Semaphore>) -> Outcome<OwnedSemaphorePermit> {
        let permit = timeout(QUEUE, from.clone().acquire_owned()).await;
        permit.map_err(|_| BUSY)?.map_err(|_| BUSY)
    }

    // From here on for threads.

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
    pub fn study(&self, account: &Account, id: i64) -> Outcome<StudyRow> {
        let row = self.library.study(StudyId(id)).map_err(|_| FAILED)?;
        let row = row.ok_or(NOT_THERE)?;
        self.may_see(account, &row)?.then_some(row).ok_or(NOT_THERE)
    }

    /// Several patients can have the same UID.
    pub fn studies_by_uid(&self, account: &Account, uid: &str) -> Outcome<Vec<StudyRow>> {
        let rows = self.library.studies_by_study_instance_uid(uid);
        let mut out = Vec::new();
        for row in rows.map_err(|_| FAILED)? {
            if self.may_see(account, &row)? {
                out.push(row);
            }
        }
        match out.is_empty() {
            true => Err(NOT_THERE),
            false => Ok(out),
        }
    }

    pub fn series(&self, study: StudyId) -> Outcome<Vec<SeriesRow>> {
        self.library.series(study).map_err(|_| FAILED)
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

    pub fn root(&self) -> &Path {
        self.library.root()
    }
}
