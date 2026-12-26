use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::runtime::{Builder, Handle, Runtime};
use tokio::sync::{Notify, watch};
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use viewer_library::{ImageId, Library, SeriesId, StudyId};
use viewer_net::DicomClient;

use crate::auto::{self, Auto, AutoConfig, AutoSearch};
use crate::content::{Content, Contents};
use crate::db::{Arrival, Db, FILE_NAME, lock, now};
use crate::error::{Error, Reason, Result};
use crate::model::*;
use crate::node_file::NodeList;
use crate::patient::PatientKey;
use crate::query::{QueryJob, StudyResult, StudySearch};
use crate::receive::{Store, UidLocks};
use crate::retrieve::{Fetching, RetrieveJob, RetrieveRequest, Tracker};
use crate::saved::{self, SavedSearch};
use crate::send::Running;
use crate::{listener, net, query, retrieve, route, send, wado};

/// State used by all tasks.
pub(crate) struct Shared {
    pub library: Library,
    pub db: Db,
    pub store: Store,
    pub stop: CancellationToken,
    pub listener: Mutex<ListenerState>,
    /// The library had no space for the last object.
    pub disk_full: AtomicBool,
    pub uid_locks: UidLocks,
    /// C-MOVE under way, whose objects come in through the listener.
    pub moves: Mutex<Vec<Arc<Tracker>>>,
    /// Studies with new objects that the rules have not seen.
    pub changed: Mutex<BTreeSet<StudyId>>,
    pub route: Notify,
    pub send: Notify,
    pub running: Mutex<Vec<Running>>,
    pub tasks: TaskTracker,
    handle: Handle,
    pub fetching: Fetching,
    pub auto: Auto,
    events: Mutex<Vec<Sender<Event>>>,
}

impl Shared {
    pub fn emit(&self, event: Event) {
        lock(&self.events).retain(|s| s.send(event).is_ok());
    }

    /// From any thread.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn_on(task, &self.handle);
    }

    /// The log must never stop the work.
    pub fn log(
        &self,
        node: Option<&str>,
        kind: ActivityKind,
        counts: ActivityCounts,
        reason: Option<Reason>,
    ) {
        match self.db.log(node, kind, counts, reason) {
            Ok(()) => self.emit(Event::Activity),
            Err(e) => tracing::error!("could not write the activity log: {e}"),
        }
    }

    pub fn route_soon(&self, study: StudyId) {
        lock(&self.changed).insert(study);
        self.route.notify_one();
    }

    /// Client for a node. Reads its certificate files.
    pub fn client_now(&self, node: &NodeConfig) -> Result<DicomClient, Reason> {
        let settings = self.db.settings().map_err(|_| Reason::Internal)?;
        net::client(&settings.ae_title, node)
    }

    pub async fn client(self: &Arc<Self>, node: &NodeConfig) -> Result<DicomClient, Reason> {
        let (shared, node) = (self.clone(), node.clone());
        let client = spawn_blocking(move || shared.client_now(&node));
        client.await.map_err(|_| Reason::Internal)?
    }
}

/// Nodes, listener, queries, the send queue and routing for one library.
///
/// Its state is in `pacs.sqlite` in the library folder. Calls block shortly
/// for the database and can be made from any thread, except where noted.
pub struct PacsService {
    shared: Arc<Shared>,
    settings: watch::Sender<Settings>,
    /// `None` only while shutting down.
    runtime: Option<Runtime>,
}

impl std::fmt::Debug for PacsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PacsService").finish_non_exhaustive()
    }
}

impl PacsService {
    /// Longest time for [`Self::shutdown`].
    pub const SHUTDOWN_LIMIT: Duration = Duration::from_secs(10);

    /// Read the settings and start the work: the listener if it is switched
    /// on, and what is left in the send queue.
    pub fn open(library: Library) -> Result<Self> {
        let store = Store::new(&library);
        Self::open_with(library, store)
    }

    pub(crate) fn open_with(library: Library, store: Store) -> Result<Self> {
        let db = Db::open(&library.root().join(FILE_NAME))?;
        let settings = db.settings()?;
        db.clean_up(settings.keep_activity_days)?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("viewer-pacs")
            .enable_all()
            .build()
            .map_err(Error::Start)?;
        let auto = Auto::load(&db)?;
        let shared = Arc::new(Shared {
            library,
            db,
            store,
            stop: CancellationToken::new(),
            listener: Mutex::new(ListenerState::Off),
            disk_full: AtomicBool::new(false),
            uid_locks: UidLocks::default(),
            moves: Mutex::default(),
            changed: Mutex::default(),
            route: Notify::new(),
            send: Notify::new(),
            running: Mutex::default(),
            tasks: TaskTracker::new(),
            handle: runtime.handle().clone(),
            fetching: Fetching::default(),
            auto,
            events: Mutex::default(),
        });
        let (sender, receiver) = watch::channel(settings);
        let on = runtime.handle();
        let tasks = &shared.tasks;
        tasks.spawn_on(listener::run(shared.clone(), receiver.clone()), on);
        tasks.spawn_on(send::run(shared.clone()), on);
        tasks.spawn_on(route::run(shared.clone()), on);
        tasks.spawn_on(auto::run(shared.clone()), on);
        tasks.spawn_on(clean_up(shared.clone(), receiver), on);
        Ok(Self {
            shared,
            settings: sender,
            runtime: Some(runtime),
        })
    }

    /// Stop everything within [`Self::SHUTDOWN_LIMIT`]. Transfers are broken
    /// off; files that were not answered are sent again the next time.
    /// `false` when something did not end in time and still uses the library.
    pub fn shutdown(mut self) -> bool {
        let start = Instant::now();
        self.shared.stop.cancel();
        self.shared.tasks.close();
        let Some(runtime) = self.runtime.take() else {
            return true;
        };
        let limit = Self::SHUTDOWN_LIMIT - Duration::from_secs(1);
        let ended = runtime.block_on(async {
            let all = self.shared.tasks.wait();
            tokio::time::timeout(limit, all).await.is_ok()
        });
        // Blocking work goes on when the task that asked for it has ended.
        // This waits for it, but does not tell whether it was in time.
        runtime.shutdown_timeout(Self::SHUTDOWN_LIMIT.saturating_sub(start.elapsed()));
        ended && Arc::strong_count(&self.shared) == 1
    }

    /// What changes from now on. Every call gives a channel of its own.
    pub fn events(&self) -> Receiver<Event> {
        let (sender, receiver) = channel();
        lock(&self.shared.events).push(sender);
        receiver
    }

    // Settings

    pub fn settings(&self) -> Settings {
        self.settings.borrow().clone()
    }

    /// Check and store the settings. The listener follows soon, see
    /// [`Self::listener_state`].
    pub fn set_settings(&self, settings: &Settings) -> Result<()> {
        settings.check()?;
        self.shared.db.set_settings(settings)?;
        self.settings.send_replace(settings.clone());
        Ok(())
    }

    pub fn listener_state(&self) -> ListenerState {
        *lock(&self.shared.listener)
    }

    // Nodes

    /// By name.
    pub fn nodes(&self) -> Result<Vec<Node>> {
        self.shared.db.nodes()
    }

    pub fn add_node(&self, config: &NodeConfig) -> Result<NodeId> {
        config.check()?;
        self.shared.db.save_node(None, config)
    }

    /// Add the nodes of a list, except those with a name that one here has already. Gives the
    /// number of those that are new. Before, the user has to agree to connections without
    /// protection, and to the answers that nodes get while [`ListenerSettings::answers`] is on.
    pub fn add_nodes(&self, list: &NodeList) -> Result<usize> {
        let mut names: BTreeSet<String> = { self.nodes()?.into_iter() }
            .map(|n| n.config.name)
            .collect();
        let mut added = 0;
        for node in &list.nodes {
            if names.insert(node.name.clone()) {
                self.add_node(node)?;
                added += 1;
            }
        }
        Ok(added)
    }

    /// Files that wait are sent to the new address.
    pub fn update_node(&self, node: NodeId, config: &NodeConfig) -> Result<()> {
        config.check()?;
        self.shared.db.save_node(Some(node), config)?;
        self.shared.send.notify_one();
        Ok(())
    }

    /// Deletes its routing rules and send jobs as well.
    pub fn remove_node(&self, node: NodeId) -> Result<()> {
        self.shared.db.delete_node(node)?;
        self.shared.stop_sending(|r| r.node == node);
        Ok(())
    }

    /// C-ECHO, and a question to its web service if it has one. The channel gets one answer.
    pub fn test_node(&self, config: &NodeConfig) -> Result<Receiver<Result<(), Reason>>> {
        config.check()?;
        let (sender, receiver) = channel();
        let (shared, node) = (self.shared.clone(), config.clone());
        self.shared.spawn(async move {
            let result = async {
                let cancel = shared.stop.child_token();
                if let Some(web) = &node.web {
                    wado::test(web, &cancel).await?;
                }
                if node.is_web_only() {
                    return Ok(());
                }
                let client = shared.client(&node).await?;
                let status = client.echo(&cancel).await;
                match status.map_err(|e| Reason::of(&e))? {
                    viewer_net::Status::SUCCESS => Ok(()),
                    status => Err(Reason::Answer(status.code())),
                }
            }
            .await;
            let counts = ActivityCounts {
                ok: result.is_ok().into(),
                failed: result.is_err().into(),
                ..Default::default()
            };
            let reason = result.err();
            shared.log(Some(&node.name), ActivityKind::Test, counts, reason);
            let _ = sender.send(result);
        });
        Ok(receiver)
    }

    // Query and retrieve

    /// Search studies on several nodes at once.
    pub fn query(&self, nodes: &[NodeId], search: &StudySearch) -> Result<QueryJob> {
        query::studies(&self.shared, nodes, search, |_| true)
    }

    /// The series of a study on a node. `patient` as the node named it, to compare them with the
    /// study of this patient in the library.
    pub fn query_series(
        &self,
        node: NodeId,
        study_uid: &str,
        patient: Option<&PatientKey>,
    ) -> Result<QueryJob> {
        query::series(&self.shared, node, study_uid, patient)
    }

    /// Fetch a study or series into the library, with the method set for the
    /// node. Fails with [`Error::ListenerOff`] when that is C-MOVE and the
    /// listener is not running.
    pub fn retrieve(&self, node: NodeId, what: &RetrieveRequest) -> Result<RetrieveJob> {
        retrieve::start(&self.shared, node, what)
    }

    /// The studies of a patient on several nodes. Those that surely are of somebody else are
    /// left out. [`PatientKey::matching`] tells for each how sure it is; the library is not
    /// changed.
    pub fn query_patient(
        &self,
        nodes: &[NodeId],
        patient: &PatientKey,
        limit: Option<u32>,
    ) -> Result<QueryJob> {
        let key = patient.clone();
        let search = patient.search(limit)?;
        let wanted = move |s: &StudyResult| key.matching(s).is_plausible();
        query::studies(&self.shared, nodes, &search, wanted)
    }

    // Searches kept under a name

    /// By name.
    pub fn saved_searches(&self) -> Result<Vec<SavedSearch>> {
        saved::all(&self.shared.db)
    }

    /// Replaces the one with this name.
    pub fn save_search(&self, search: &SavedSearch) -> Result<()> {
        saved::save(&self.shared.db, search)
    }

    pub fn remove_saved(&self, name: &str) -> Result<()> {
        saved::remove(&self.shared.db, name)
    }

    // Searches that repeat

    /// In the order they were made.
    pub fn auto_searches(&self) -> Vec<AutoSearch> {
        self.shared.auto.all()
    }

    pub fn add_auto(&self, config: &AutoConfig) -> Result<AutoId> {
        self.shared.auto.save(&self.shared, None, config)
    }

    /// What runs for it is cancelled when something else is asked for now.
    pub fn update_auto(&self, id: AutoId, config: &AutoConfig) -> Result<()> {
        let saved = self.shared.auto.save(&self.shared, Some(id), config);
        saved.map(drop)
    }

    /// What it has fetched stays in the library.
    pub fn remove_auto(&self, id: AutoId) -> Result<()> {
        self.shared.auto.remove(&self.shared, id)
    }

    pub fn auto_paused(&self) -> bool {
        self.shared.auto.is_paused()
    }

    /// Holds all of them, and stops what they are doing. Remembered.
    pub fn pause_auto(&self, paused: bool) -> Result<()> {
        self.shared.auto.pause(&self.shared, paused)
    }

    /// Once and soon, also when it is switched off or everything is paused. After the
    /// run that is going on, if there is one.
    pub fn run_auto_now(&self, id: AutoId) -> Result<()> {
        self.shared.auto.run_now(id)
    }

    /// The user has seen what it found.
    pub fn auto_looked(&self, id: AutoId) {
        self.shared.auto.looked(id);
    }

    // Sending

    /// Queue every object of a study, reports included.
    pub fn send_study(&self, study: StudyId, node: NodeId, when: Schedule) -> Result<JobId> {
        let files = self.shared.library.study_files(study)?;
        let images: Vec<_> = files.iter().map(|f| f.image).collect();
        self.send_images(&images, node, when)
    }

    /// Queue what is chosen of these studies.
    pub fn send_studies(
        &self,
        studies: &[StudyId],
        what: Content,
        node: NodeId,
        when: Schedule,
    ) -> Result<JobId> {
        let images = Contents::of(&self.shared.library, studies)?.images(what);
        self.send_images(&images, node, when)
    }

    /// Queue what is chosen of these series, each with the study that it is in.
    pub fn send_series(
        &self,
        series: &[(StudyId, SeriesId)],
        what: Content,
        node: NodeId,
        when: Schedule,
    ) -> Result<JobId> {
        let images = Contents::of_series(&self.shared.library, series)?.images(what);
        self.send_images(&images, node, when)
    }

    /// Queue objects.
    pub fn send_images(&self, images: &[ImageId], node: NodeId, when: Schedule) -> Result<JobId> {
        if images.is_empty() {
            return Err(Error::Invalid("there is nothing to send"));
        }
        if !self.shared.db.node(node)?.config.for_send {
            return Err(Error::Invalid("nothing is sent to this node"));
        }
        let job = self.shared.db.add_job(node, when, images)?;
        self.shared.emit(Event::Job(job));
        self.shared.send.notify_one();
        Ok(job)
    }

    /// Latest first.
    pub fn send_jobs(&self) -> Result<Vec<SendJob>> {
        self.shared.db.jobs()
    }

    pub fn send_job(&self, job: JobId) -> Result<SendJob> {
        let mut jobs = self.send_jobs()?.into_iter();
        jobs.find(|j| j.id == job)
            .ok_or(Error::NotFound("send job"))
    }

    pub fn send_job_files(&self, job: JobId) -> Result<Vec<SendFile>> {
        self.shared.db.job_files(job)
    }

    /// Send what has not been sent, now, whatever went wrong before.
    pub fn retry_send_job(&self, job: JobId) -> Result<()> {
        self.shared.db.retry_job(job)?;
        self.shared.emit(Event::Job(job));
        self.shared.send.notify_one();
        Ok(())
    }

    pub fn cancel_send_job(&self, job: JobId) -> Result<()> {
        self.shared.db.cancel_job(job)?;
        self.shared.stop_sending(|r| r.jobs.contains(&job));
        self.shared.emit(Event::Job(job));
        Ok(())
    }

    pub fn clear_finished_send_jobs(&self) -> Result<()> {
        self.shared.db.clear_finished_jobs()
    }

    // Routing

    /// In the order they were made.
    pub fn rules(&self) -> Result<Vec<Rule>> {
        self.shared.db.rules()
    }

    /// The rule applies to objects that arrive from now on.
    pub fn add_rule(&self, config: &RuleConfig) -> Result<RuleId> {
        self.shared.db.save_rule(None, config)
    }

    /// With another filter, node or trigger, or after being switched on, the
    /// rule applies to objects that arrive from now on.
    pub fn update_rule(&self, rule: RuleId, config: &RuleConfig) -> Result<()> {
        self.shared.db.save_rule(Some(rule), config).map(drop)
    }

    /// Send these studies as the rule says, as far as they match its filter: whether it is
    /// switched on or not, and again when it has sent them before. Its trigger does not count.
    pub fn apply_rule(&self, rule: RuleId, studies: &[StudyId]) -> Result<Applied> {
        self.shared.apply_rule(rule, studies)
    }

    /// What the rule has queued is still sent.
    pub fn remove_rule(&self, rule: RuleId) -> Result<()> {
        self.shared.db.delete_rule(rule)
    }

    /// Tell the routing rules about imports, with
    /// [`viewer_library::ImportSummary::studies`]. Objects that came over the
    /// network are recognised, whoever imported them.
    ///
    /// All objects of these studies count as imported now, because the
    /// library does not tell which ones are new. Takes a while for large
    /// studies, so call it from a background thread.
    pub fn note_imported(&self, studies: &[StudyId]) -> Result<()> {
        for study in studies {
            let Some(row) = self.shared.library.study(*study)? else {
                continue;
            };
            let study_uid = row.study_instance_uid.unwrap_or_default();
            let received = self.shared.db.arrivals(&study_uid)?;
            let received: BTreeSet<&str> = received
                .iter()
                .filter(|a| a.origin == Origin::Received)
                .map(|a| a.sop_uid.as_str())
                .collect();
            let time = now();
            let files = self.shared.library.study_files(*study)?.into_iter();
            let arrivals: Vec<_> = files
                .filter(|f| f.study == *study)
                .filter_map(|f| f.sop_instance_uid)
                .filter(|uid| !received.contains(uid.as_str()))
                .map(|sop_uid| Arrival {
                    study_uid: study_uid.clone(),
                    sop_uid,
                    origin: Origin::Imported,
                    node: None,
                    time,
                })
                .collect();
            self.shared.db.add_arrivals(&arrivals)?;
            self.shared.route_soon(*study);
        }
        Ok(())
    }

    // Activity

    /// Latest first.
    pub fn activity(&self, limit: u32) -> Result<Vec<Activity>> {
        self.shared.db.activity(limit)
    }

    #[cfg(test)]
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }
}

impl Drop for PacsService {
    /// Stops everything without waiting. Use [`Self::shutdown`] to know that
    /// the library is not used any more.
    fn drop(&mut self) {
        self.shared.stop.cancel();
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Once a day; also done on opening.
async fn clean_up(shared: Arc<Shared>, settings: watch::Receiver<Settings>) {
    loop {
        tokio::select! {
            () = shared.stop.cancelled() => return,
            () = tokio::time::sleep(Duration::from_secs(86_400)) => {}
        }
        let days = settings.borrow().keep_activity_days;
        let shared = shared.clone();
        let done = spawn_blocking(move || shared.db.clean_up(days)).await;
        if !matches!(done, Ok(Ok(()))) {
            tracing::warn!("could not remove old activity");
        }
    }
}
