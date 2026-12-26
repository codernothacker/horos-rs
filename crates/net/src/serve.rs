//! Answering the searches and retrieves of other nodes: Query/Retrieve SCP with the Patient
//! Root and the Study Root.
//!
//! What there is to find, and who may ask, is up to an [`Archive`]. Nobody is answered whom it
//! does not know, and it names the node that a C-MOVE sends to. Here are the messages, their
//! order and the limits.

use crate::assoc::{Association, Context, Ctl};
use crate::command::{Command, elem, field};
use crate::dataset;
use crate::error::{ProtocolError, Result};
use crate::scu::{DicomClient, SendAs};
use crate::status::Status;
use crate::store::{Originator, Sending, StoreOutcome, Transcoder};
use crate::uid;
use dicom_core::header::Header;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use std::any::Any;
use std::fmt;
use std::net::SocketAddr;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Largest identifier of a request.
const MAX_IDENTIFIER: usize = 1 << 20;
const MAX_KEYS: usize = 256;
/// Longest value of a key other than a list of UIDs. Texts to search for are much shorter.
const MAX_TEXT: usize = 4096;
/// The counters have 16 bits.
const MAX_FILES: usize = u16::MAX as usize;
/// In Explicit VR a list of UIDs has a length of 16 bits.
const MAX_FAILED_LIST: usize = 60_000;
/// A peer that waits hears at least this often from us.
const SIGN_OF_LIFE: Duration = Duration::from_secs(10);

/// Limits for answering, beside those of the [`crate::ScpConfig`].
#[derive(Clone, Debug)]
pub struct ServeLimits {
    /// Matches for one search. It fails after them with "out of resources", so that nobody
    /// takes a part for the whole.
    pub results: usize,
    /// For one search.
    pub find_time: Duration,
    /// For one retrieve.
    pub retrieve_time: Duration,
    /// Searches at the same time. Further ones are refused.
    pub finds: usize,
    /// Retrieves at the same time. Further ones are refused.
    pub retrieves: usize,
}

impl Default for ServeLimits {
    fn default() -> Self {
        Self {
            results: 10_000,
            find_time: Duration::from_secs(120),
            retrieve_time: Duration::from_secs(6 * 60 * 60),
            finds: 8,
            retrieves: 4,
        }
    }
}

/// Who asks. **No authentication**: any program can claim an AE title, and an address proves
/// little more. Use mutual TLS where that matters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub ae_title: String,
    pub address: SocketAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    Patient,
    Study,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Patient,
    Study,
    Series,
    Image,
}

impl Level {
    /// The key that names one thing of this level.
    pub fn unique_key(self) -> Tag {
        match self {
            Self::Patient => tags::PATIENT_ID,
            Self::Study => tags::STUDY_INSTANCE_UID,
            Self::Series => tags::SERIES_INSTANCE_UID,
            Self::Image => tags::SOP_INSTANCE_UID,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Patient => "PATIENT",
            Self::Study => "STUDY",
            Self::Series => "SERIES",
            Self::Image => "IMAGE",
        }
    }
}

/// An attribute that is asked for.
#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    pub tag: Tag,
    pub vr: VR,
    /// What it has to match, with backslashes between several values. Empty when it is only to
    /// be told.
    pub value: String,
}

/// The identifier of a C-FIND, C-MOVE or C-GET request, checked.
///
/// The unique keys of all levels above the one that is asked for are there and have one value;
/// UIDs have the syntax of a UID.
#[derive(Clone, PartialEq, Eq)]
pub struct Question {
    pub root: Root,
    pub level: Level,
    pub keys: Vec<Key>,
    /// The character set that the peer uses, as it writes it. Empty when it names none.
    pub character_set: String,
}

impl fmt::Debug for Question {
    /// Without the values, which usually are about a patient.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Question")
            .field("root", &self.root)
            .field("level", &self.level)
            .field("keys", &self.keys.len())
            .finish_non_exhaustive()
    }
}

impl Question {
    /// Read the identifier of a request. The status is what the peer is told when it is wrong.
    pub fn read(
        root: Root,
        identifier: &InMemDicomObject,
        retrieve: bool,
    ) -> std::result::Result<Self, Status> {
        const WRONG: Status = Status::DATASET_MISMATCH;
        let text = |tag| {
            let value = identifier.get(tag).and_then(|e| e.to_str().ok());
            value.map(|v| clean(&v)).unwrap_or_default()
        };
        let level = match text(tags::QUERY_RETRIEVE_LEVEL).as_str() {
            "PATIENT" if root == Root::Patient => Level::Patient,
            "STUDY" => Level::Study,
            "SERIES" => Level::Series,
            "IMAGE" => Level::Image,
            _ => return Err(WRONG),
        };
        let mut keys = Vec::new();
        for element in identifier.iter() {
            let tag = element.tag();
            let about_the_question = [
                tags::SPECIFIC_CHARACTER_SET,
                tags::QUERY_RETRIEVE_LEVEL,
                tags::QUERY_RETRIEVE_VIEW,
                tags::TIMEZONE_OFFSET_FROM_UTC,
            ];
            if tag.element() == 0 || about_the_question.contains(&tag) {
                continue;
            }
            if keys.len() == MAX_KEYS {
                return Err(Status::CANNOT_UNDERSTAND);
            }
            // Sequences have no text, and nobody here answers them.
            let value = element.to_str().map(|v| clean(&v)).unwrap_or_default();
            let vr = element.vr();
            if vr != VR::UI && value.len() > MAX_TEXT {
                return Err(Status::CANNOT_UNDERSTAND);
            }
            keys.push(Key { tag, vr, value });
        }
        let out = Self {
            root,
            level,
            keys,
            character_set: text(tags::SPECIFIC_CHARACTER_SET),
        };
        let top = match root {
            Root::Patient => Level::Patient,
            Root::Study => Level::Study,
        };
        for above in [Level::Patient, Level::Study, Level::Series, Level::Image] {
            if above < top || above > level {
                continue;
            }
            let one = above != level;
            let fine = if above == Level::Patient {
                let id = out.value(tags::PATIENT_ID);
                let exact = !id.is_empty() && !id.contains(['*', '?', '\\']);
                exact || !(one || retrieve)
            } else {
                let uids = out.list(above.unique_key());
                // Some peers write `*` for "all of them".
                let any = !one && !retrieve && (uids.is_empty() || uids == ["*"]);
                let several = !uids.is_empty() && (!one || uids.len() == 1);
                any || several && uids.iter().all(|u| uid::is_valid(u))
            };
            if !fine {
                return Err(WRONG);
            }
        }
        Ok(out)
    }

    /// Empty when nothing is asked about it.
    pub fn value(&self, tag: Tag) -> &str {
        let key = self.keys.iter().find(|k| k.tag == tag);
        key.map_or("", |k| k.value.as_str())
    }

    /// Several values, such as UIDs.
    pub fn list(&self, tag: Tag) -> Vec<&str> {
        let values = self.value(tag).split('\\').map(str::trim);
        values.filter(|v| !v.is_empty()).collect()
    }
}

fn clean(text: &str) -> String {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\0')
        .replace('\0', "")
}

/// A match for a search.
pub struct Match {
    /// With the level and the character set, if it needs one.
    pub object: InMemDicomObject,
    /// Whether everything that was asked for is answered.
    pub complete: bool,
}

/// Files to be sent for a retrieve.
pub struct Files {
    pub paths: Vec<PathBuf>,
    /// Kept until they are sent, for whatever makes them stay where they are.
    pub hold: Box<dyn Any + Send>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    Find,
    Move,
    Get,
}

/// How a request ended. Has nothing about a patient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServedEvent {
    pub what: Served,
    /// The final status. `None` when the connection ended before.
    pub status: Option<Status>,
    /// Matches told, or objects sent.
    pub done: u32,
    /// Objects that could not be sent.
    pub failed: u32,
}

/// What can be searched and retrieved. All calls may block, and come from several threads.
pub trait Archive: Send + Sync + 'static {
    /// Whether this peer is answered at all. Asked for each association and each request.
    fn knows(&self, caller: &Caller) -> bool;

    /// Hand over the matches of a search until there are no more, `found` breaks off or `stop`
    /// is cancelled. The status is the final one, [`Status::SUCCESS`] when all went well.
    fn find(
        &self,
        caller: &Caller,
        question: &Question,
        found: &mut dyn FnMut(Match) -> ControlFlow<()>,
        stop: &CancellationToken,
    ) -> Status;

    /// The files that a retrieve asks for. None is no error.
    fn files(&self, caller: &Caller, question: &Question) -> std::result::Result<Files, Status>;

    /// The connection to the node with this AE title, for a C-MOVE of `caller`.
    /// [`Status::MOVE_DESTINATION_UNKNOWN`] when nothing is to be sent there.
    fn destination(
        &self,
        caller: &Caller,
        ae_title: &str,
    ) -> std::result::Result<DicomClient, Status>;

    /// A peer that is not answered got in because it may send, asked for a search or a retrieve,
    /// and has sent nothing. Told once, when its association has ended.
    fn turned_away(&self, _caller: &Caller) {}

    /// For peers that do not take the files as they are.
    fn transcoder(&self) -> Option<Arc<dyn Transcoder>> {
        None
    }

    /// A request has ended.
    fn served(&self, _caller: &Caller, _event: ServedEvent) {}
}

/// Tells how a request ended, also when its association was cut off.
struct Report {
    archive: Arc<dyn Archive>,
    caller: Caller,
    event: ServedEvent,
}

impl Drop for Report {
    fn drop(&mut self) {
        let (archive, caller, event) = (self.archive.clone(), self.caller.clone(), self.event);
        // Writing it down may block.
        match tokio::runtime::Handle::try_current() {
            Ok(on) => drop(on.spawn_blocking(move || archive.served(&caller, event))),
            Err(_) => archive.served(&caller, event),
        }
    }
}

pub(crate) struct Answering {
    pub archive: Arc<dyn Archive>,
    limits: ServeLimits,
    finds: Semaphore,
    retrieves: Semaphore,
}

/// The services and their information models.
const MODELS: [(&str, u16, Root); 6] = [
    (uid::STUDY_ROOT_FIND, field::C_FIND_RQ, Root::Study),
    (uid::STUDY_ROOT_MOVE, field::C_MOVE_RQ, Root::Study),
    (uid::STUDY_ROOT_GET, field::C_GET_RQ, Root::Study),
    (uid::PATIENT_ROOT_FIND, field::C_FIND_RQ, Root::Patient),
    (uid::PATIENT_ROOT_MOVE, field::C_MOVE_RQ, Root::Patient),
    (uid::PATIENT_ROOT_GET, field::C_GET_RQ, Root::Patient),
];

pub(crate) fn is_model(abstract_syntax: &str) -> bool {
    MODELS.iter().any(|m| m.0 == abstract_syntax)
}

/// Whether this is a request that [`Answering::answer`] takes on this context.
pub(crate) fn asks(context: &Context, command: u16) -> bool {
    root(context, command).is_some()
}

fn root(context: &Context, command: u16) -> Option<Root> {
    let mut models = MODELS.iter();
    let model = models.find(|m| m.0 == context.abstract_syntax && m.1 == command);
    model.map(|m| m.2)
}

/// Sub-operations of a retrieve.
#[derive(Clone, Copy, Default)]
struct Counts {
    remaining: u16,
    completed: u16,
    failed: u16,
    warning: u16,
}

impl Counts {
    fn add(&mut self, outcome: &StoreOutcome) {
        let count = match outcome {
            StoreOutcome::Answered { status, .. } if *status == Status::SUCCESS => {
                &mut self.completed
            }
            StoreOutcome::Answered { status, .. } if status.is_accepted() => &mut self.warning,
            // Whoever ended it says whether it is left over or lost.
            StoreOutcome::NotCompleted => return,
            _ => &mut self.failed,
        };
        *count += 1;
        self.remaining = self.remaining.saturating_sub(1);
    }

    fn pending(self, request: &Command) -> Result<Command> {
        let rsp = self.done(request.response(Status::PENDING)?);
        Ok(rsp.u16(elem::REMAINING, self.remaining))
    }

    fn done(self, response: Command) -> Command {
        response
            .u16(elem::COMPLETED, self.completed)
            .u16(elem::FAILED, self.failed)
            .u16(elem::WARNING, self.warning)
    }

    /// PS3.4 C.4.2.1.5 and C.4.3.1.4.
    fn status(self) -> Status {
        match (self.failed, self.warning, self.completed) {
            (0, 0, _) => Status::SUCCESS,
            (1.., 0, 0) => Status::CANNOT_PERFORM_SUBOPERATIONS,
            _ => Status::WARNING,
        }
    }
}

/// How the sending for a retrieve has ended.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Every file had its turn.
    All,
    Cancelled,
    /// No time is left, or the destination has gone.
    Broken,
}

/// The request that is being answered.
struct Asked<'a> {
    assoc: &'a mut Association,
    context: Context,
    request: &'a Command,
    message_id: u16,
    /// Ends everything at once.
    stop: &'a CancellationToken,
}

impl Asked<'_> {
    async fn respond(&mut self, response: Command, data: Option<InMemDicomObject>) -> Result<()> {
        let Some(object) = data else {
            return self.assoc.send_command(self.context.id, &response).await;
        };
        let data = dataset::encode(&object, &self.context.transfer_syntax)?;
        self.assoc
            .send_command(self.context.id, &response.with_data_set())
            .await?;
        let len = data.len() as u64;
        self.assoc
            .send_dataset(self.context.id, &mut data.as_slice(), len, Some(self.stop))
            .await
    }

    async fn refuse(&mut self, status: Status) -> Result<()> {
        let response = self.request.response(status)?;
        self.respond(response, None).await
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::result::Result<T, Status> {
    let done = spawn_blocking(work).await;
    done.map_err(|_| Status::PROCESSING_FAILURE)
}

impl Answering {
    pub fn new(archive: Arc<dyn Archive>, limits: ServeLimits) -> Self {
        Self {
            archive,
            finds: Semaphore::new(limits.finds),
            retrieves: Semaphore::new(limits.retrieves),
            limits,
        }
    }

    pub fn turned_away(&self, caller: Caller) {
        let archive = self.archive.clone();
        // Writing it down may block.
        drop(spawn_blocking(move || archive.turned_away(&caller)));
    }

    /// Answer a request for which [`asks`] is true. After an error the association must be
    /// aborted.
    pub async fn answer(
        &self,
        assoc: &mut Association,
        context_id: u8,
        request: &Command,
        caller: &Caller,
        stop: &CancellationToken,
    ) -> Result<()> {
        let context = assoc.context(context_id)?.clone();
        let command = request.command_field()?;
        let root = root(&context, command).ok_or(ProtocolError::UnexpectedCommand)?;
        let message_id = request.message_id()?;
        let what = match command {
            field::C_FIND_RQ => Served::Find,
            field::C_MOVE_RQ => Served::Move,
            _ => Served::Get,
        };
        let identifier = match request.has_data_set()? {
            true => {
                let mut ctl = Ctl::abort_on(stop);
                let data = assoc.recv_dataset(context_id, MAX_IDENTIFIER, &mut ctl);
                dataset::decode(&data.await?, &context.transfer_syntax).ok()
            }
            false => None,
        };
        let mut asked = Asked {
            assoc,
            context,
            request,
            message_id,
            stop,
        };
        let mut report = Report {
            archive: self.archive.clone(),
            caller: caller.clone(),
            event: ServedEvent {
                what,
                status: None,
                done: 0,
                failed: 0,
            },
        };
        let question = match identifier {
            Some(object) => Question::read(root, &object, what != Served::Find),
            None => Err(Status::CANNOT_UNDERSTAND),
        };
        // An association may last, and the node may have been taken out of the list.
        let (archive, by) = (self.archive.clone(), caller.clone());
        let known = blocking(move || archive.knows(&by)).await;
        let question = match known {
            Ok(true) => question,
            _ => Err(Status::NOT_AUTHORIZED),
        };
        let slots = match what {
            Served::Find => &self.finds,
            _ => &self.retrieves,
        };
        // Refused rather than kept waiting: the peer can tell its user then.
        let slot = slots.try_acquire().map_err(|_| Status::OUT_OF_RESOURCES);
        let event = &mut report.event;
        let status = match question.and_then(|q| slot.map(|s| (q, s))) {
            Err(status) => {
                asked.refuse(status).await?;
                status
            }
            Ok((question, _slot)) => match what {
                Served::Find => self.find(&mut asked, caller, question, event).await?,
                Served::Move => self.move_to(&mut asked, caller, question, event).await?,
                Served::Get => self.get(&mut asked, caller, question, event).await?,
            },
        };
        report.event.status = Some(status);
        Ok(())
    }

    async fn find(
        &self,
        asked: &mut Asked<'_>,
        caller: &Caller,
        question: Question,
        event: &mut ServedEvent,
    ) -> Result<Status> {
        let (sender, mut matches) = mpsc::channel(32);
        let work = CancellationToken::new();
        // However this ends, the search does too.
        let _ended = work.clone().drop_guard();
        let (archive, caller) = (self.archive.clone(), caller.clone());
        let search = blocking(move || {
            let mut found = |m: Match| match sender.blocking_send(m) {
                Ok(()) => ControlFlow::Continue(()),
                Err(_) => ControlFlow::Break(()),
            };
            archive.find(&caller, &question, &mut found, &work)
        });
        tokio::pin!(search);
        let until = Instant::now() + self.limits.find_time;
        let mut ended = None;
        let status = loop {
            tokio::select! {
                biased;
                cancelled = asked.assoc.recv_cancel(asked.stop) => {
                    if cancelled? == asked.message_id {
                        break Status::CANCEL;
                    }
                }
                () = tokio::time::sleep_until(until) => break Status::OUT_OF_RESOURCES,
                status = &mut search, if ended.is_none() => {
                    ended = Some(status.unwrap_or_else(|failed| failed));
                }
                next = matches.recv() => match next {
                    Some(_) if event.done as usize >= self.limits.results => {
                        break Status::OUT_OF_RESOURCES;
                    }
                    Some(found) => {
                        let status = match found.complete {
                            true => Status::PENDING,
                            false => Status::PENDING_UNSUPPORTED_KEYS,
                        };
                        let response = asked.request.response(status)?;
                        asked.respond(response, Some(found.object)).await?;
                        event.done += 1;
                    }
                    None => match ended {
                        Some(status) => break status,
                        // The channel closes just before the search returns.
                        None => break search.await.unwrap_or_else(|failed| failed),
                    },
                }
            }
        };
        let response = asked.request.response(status)?;
        asked.respond(response, None).await?;
        Ok(status)
    }

    /// The files, or the status with which the retrieve ends at once.
    async fn files(
        &self,
        caller: &Caller,
        question: Question,
    ) -> std::result::Result<Files, Status> {
        let (archive, caller) = (self.archive.clone(), caller.clone());
        let files = blocking(move || archive.files(&caller, &question)).await??;
        match files.paths.len() {
            0..=MAX_FILES => Ok(files),
            _ => Err(Status::CANNOT_COUNT_MATCHES),
        }
    }

    async fn move_to(
        &self,
        asked: &mut Asked<'_>,
        caller: &Caller,
        question: Question,
        event: &mut ServedEvent,
    ) -> Result<Status> {
        let until = Instant::now() + self.limits.retrieve_time;
        let ae_title = asked.request.get_uid(elem::MOVE_DESTINATION);
        let ae_title = ae_title.unwrap_or_default().to_owned();
        let prepare = async {
            let (archive, by) = (self.archive.clone(), caller.clone());
            let client = blocking(move || archive.destination(&by, &ae_title)).await??;
            Ok::<_, Status>((client, self.files(caller, question).await?))
        };
        let (client, files) = match prepare.await {
            Ok(ready) => ready,
            Err(status) => {
                asked.refuse(status).await?;
                return Ok(status);
            }
        };
        let mut counts = Counts {
            remaining: files.paths.len() as u16,
            ..Counts::default()
        };
        if files.paths.is_empty() {
            return finish(asked, counts, End::All, Vec::new(), event).await;
        }
        let originator = Originator {
            ae_title: caller.ae_title.clone(),
            message_id: asked.message_id,
        };
        let cancel = asked.stop.child_token();
        // Also when this side of it is cut off.
        let _ended = cancel.clone().drop_guard();
        let (sender, mut outcomes) = mpsc::unbounded_channel();
        let on_item = move |item: &crate::StoreItem| drop(sender.send(item.outcome.clone()));
        let transcoder = self.archive.transcoder();
        let paths = &files.paths;
        let sending = client.store_for(paths, transcoder, Some(originator), on_item, &cancel);
        tokio::pin!(sending);
        let mut end = End::All;
        let mut alive = tokio::time::interval(SIGN_OF_LIFE);
        let report = loop {
            tokio::select! {
                biased;
                cancelled = asked.assoc.recv_cancel(asked.stop) => {
                    if cancelled? == asked.message_id {
                        end = End::Cancelled;
                        cancel.cancel();
                    }
                }
                () = tokio::time::sleep_until(until), if end == End::All => {
                    end = End::Broken;
                    cancel.cancel();
                }
                Some(outcome) = outcomes.recv() => {
                    counts.add(&outcome);
                    if end == End::All && outcome != StoreOutcome::NotCompleted {
                        let pending = counts.pending(asked.request)?;
                        asked.respond(pending, None).await?;
                    }
                }
                _ = alive.tick() => {
                    let pending = counts.pending(asked.request)?;
                    asked.respond(pending, None).await?;
                }
                report = &mut sending => break report,
            }
        };
        while let Ok(outcome) = outcomes.try_recv() {
            counts.add(&outcome);
        }
        if end == End::All && !report.as_ref().is_ok_and(|r| r.interrupted.is_none()) {
            end = End::Broken;
        }
        let failed = match report {
            Ok(report) => {
                let items = report.items.into_iter();
                let failed = items.filter(|i| {
                    !i.outcome.is_accepted()
                        && (end == End::Broken || i.outcome != StoreOutcome::NotCompleted)
                });
                failed.map(|i| i.path).collect()
            }
            Err(_) => files.paths.clone(),
        };
        finish(asked, counts, end, failed, event).await
    }

    async fn get(
        &self,
        asked: &mut Asked<'_>,
        caller: &Caller,
        question: Question,
        event: &mut ServedEvent,
    ) -> Result<Status> {
        let until = Instant::now() + self.limits.retrieve_time;
        let files = match self.files(caller, question).await {
            Ok(files) => files,
            Err(status) => {
                asked.refuse(status).await?;
                return Ok(status);
            }
        };
        let mut counts = Counts {
            remaining: files.paths.len() as u16,
            ..Counts::default()
        };
        let transcoder = self.archive.transcoder();
        let mut end = End::All;
        let mut failed = Vec::new();
        // Another number than that of the request, which would be hard to tell apart in a log.
        let own = asked.message_id;
        let ids = (1..=u16::MAX).cycle().filter(|id| *id != own);
        for (path, message_id) in files.paths.iter().zip(ids) {
            if Instant::now() >= until {
                end = End::Broken;
                let left = files.paths.len() - usize::from(counts.remaining);
                failed.extend_from_slice(&files.paths[left..]);
                break;
            }
            let own = path.clone();
            let info = blocking(move || dataset::inspect(&own)).await;
            let outcome = match info {
                Ok(Ok(info)) => {
                    let sending = Sending {
                        message_id,
                        path,
                        info: &info,
                        transcoder: transcoder.as_ref(),
                        send_as: &SendAs::Stored,
                        originator: None,
                    };
                    match sending.request(asked.assoc, asked.stop).await? {
                        Err(outcome) => outcome,
                        Ok(context) => {
                            let response = loop {
                                let mut ctl = Ctl::abort_on(asked.stop);
                                let next = asked.assoc.recv_command(&mut ctl).await?;
                                let (_, response) = next.ok_or(ProtocolError::UnexpectedPdu)?;
                                if response.command_field()? != field::C_CANCEL_RQ {
                                    break response;
                                }
                                if response.cancelled_id()? == asked.message_id {
                                    end = End::Cancelled;
                                }
                            };
                            response.expect_response(field::C_STORE_RQ, message_id)?;
                            sending.outcome(&response, context)?
                        }
                    }
                }
                _ => StoreOutcome::Unreadable,
            };
            let before = counts.failed;
            counts.add(&outcome);
            if counts.failed > before {
                failed.push(path.clone());
            }
            if end == End::Cancelled {
                break;
            }
            if counts.remaining > 0 {
                let pending = counts.pending(asked.request)?;
                asked.respond(pending, None).await?;
            }
        }
        finish(asked, counts, end, failed, event).await
    }
}

/// The last response of a retrieve.
async fn finish(
    asked: &mut Asked<'_>,
    mut counts: Counts,
    end: End,
    failed: Vec<PathBuf>,
    event: &mut ServedEvent,
) -> Result<Status> {
    if end != End::Cancelled {
        // What had no turn will not get one.
        counts.failed += std::mem::take(&mut counts.remaining);
    }
    let status = match end {
        End::Cancelled => Status::CANCEL,
        _ => counts.status(),
    };
    event.done = u32::from(counts.completed) + u32::from(counts.warning);
    event.failed = counts.failed.into();
    let mut response = counts.done(asked.request.response(status)?);
    if end == End::Cancelled {
        response = response.u16(elem::REMAINING, counts.remaining);
    }
    let list = match failed.is_empty() {
        true => None,
        false => blocking(move || failed_list(&failed)).await.ok().flatten(),
    };
    asked.respond(response, list).await?;
    Ok(status)
}

/// The UIDs of objects that were not sent, as many as fit.
fn failed_list(paths: &[PathBuf]) -> Option<InMemDicomObject> {
    let mut room = MAX_FAILED_LIST;
    let mut uids = Vec::new();
    for path in paths {
        let Ok(info) = dataset::inspect(path) else {
            continue;
        };
        let Some(left) = room.checked_sub(info.sop_instance.len() + 1) else {
            break;
        };
        room = left;
        uids.push(info.sop_instance);
    }
    let list = PrimitiveValue::Strs(uids.into());
    (!matches!(&list, PrimitiveValue::Strs(l) if l.is_empty())).then(|| {
        InMemDicomObject::from_element_iter([DataElement::new(
            tags::FAILED_SOP_INSTANCE_UID_LIST,
            VR::UI,
            list,
        )])
    })
}
