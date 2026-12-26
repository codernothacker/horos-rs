//! Study Root C-FIND, C-MOVE and C-GET SCU.

use crate::assoc::{Association, Ctl, MAX_CONTEXTS};
use crate::command::{Command, elem, field};
use crate::dataset;
use crate::error::{Error, ProtocolError, Result, TimeoutKind};
use crate::receive::{Receiver, StorageConfig, StoreHandler, answer_other};
use crate::scu::{DicomClient, finish, uncompressed_context};
use crate::status::Status;
use crate::uid;
use dicom_core::{DataDictionary, DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{StandardDataDictionary, tags};
use dicom_object::InMemDicomObject;
use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

/// Limit for one C-FIND match or list of failed instances.
const MAX_IDENTIFIER: usize = 16 * 1024 * 1024;
/// Matches that [`DicomClient::find`] collects. The query is cancelled after them.
const MAX_MATCHES: usize = 100_000;
/// Every operation has its own association with a single request.
const MESSAGE_ID: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryLevel {
    Study,
    Series,
    Image,
}

impl QueryLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Study => "STUDY",
            Self::Series => "SERIES",
            Self::Image => "IMAGE",
        }
    }
}

/// A C-FIND identifier. Matching values may contain the wildcards and ranges
/// of the DICOM standard.
#[derive(Clone)]
pub struct Query {
    level: QueryLevel,
    identifier: InMemDicomObject,
}

impl fmt::Debug for Query {
    /// Without the identifier, which usually has patient data.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Query")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

impl Query {
    /// Search studies, returning the attributes of a study list.
    pub fn studies() -> Self {
        Self::new(QueryLevel::Study).returning(&[
            tags::STUDY_INSTANCE_UID,
            tags::STUDY_DATE,
            tags::STUDY_TIME,
            tags::STUDY_ID,
            tags::STUDY_DESCRIPTION,
            tags::ACCESSION_NUMBER,
            tags::MODALITIES_IN_STUDY,
            tags::PATIENT_NAME,
            tags::PATIENT_ID,
            tags::PATIENT_BIRTH_DATE,
            tags::PATIENT_SEX,
            tags::REFERRING_PHYSICIAN_NAME,
            tags::INSTITUTION_NAME,
            tags::NUMBER_OF_STUDY_RELATED_SERIES,
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
        ])
    }

    /// Search the series of a study.
    pub fn series(study_uid: &str) -> Self {
        Self::new(QueryLevel::Series)
            .matching(tags::STUDY_INSTANCE_UID, study_uid)
            .returning(&[
                tags::SERIES_INSTANCE_UID,
                tags::MODALITY,
                tags::SERIES_NUMBER,
                tags::SERIES_DESCRIPTION,
                tags::SERIES_DATE,
                tags::SERIES_TIME,
                tags::NUMBER_OF_SERIES_RELATED_INSTANCES,
            ])
    }

    /// Search the images of a series.
    pub fn images(study_uid: &str, series_uid: &str) -> Self {
        Self::new(QueryLevel::Image)
            .matching(tags::STUDY_INSTANCE_UID, study_uid)
            .matching(tags::SERIES_INSTANCE_UID, series_uid)
            .returning(&[
                tags::SOP_INSTANCE_UID,
                tags::SOP_CLASS_UID,
                tags::INSTANCE_NUMBER,
                tags::NUMBER_OF_FRAMES,
            ])
    }

    /// A query without any key except the level.
    pub fn new(level: QueryLevel) -> Self {
        Self::from_identifier(level, InMemDicomObject::new_empty())
    }

    /// Use a prepared identifier. The level is set in it.
    pub fn from_identifier(level: QueryLevel, mut identifier: InMemDicomObject) -> Self {
        identifier.put(DataElement::new(
            tags::QUERY_RETRIEVE_LEVEL,
            VR::CS,
            PrimitiveValue::from(level.as_str()),
        ));
        Self { level, identifier }
    }

    /// Match `tag` against `value`.
    pub fn matching(mut self, tag: Tag, value: &str) -> Self {
        if !value.is_ascii() {
            self.identifier.put(DataElement::new(
                tags::SPECIFIC_CHARACTER_SET,
                VR::CS,
                PrimitiveValue::from("ISO_IR 192"),
            ));
        }
        self.put(tag, PrimitiveValue::from(value));
        self
    }

    /// The identifier in another character set, if that has all letters in it. `None` when there
    /// is nothing to change.
    fn with_letters_of(&self, set: &str) -> Option<InMemDicomObject> {
        self.identifier.get(tags::SPECIFIC_CHARACTER_SET)?;
        let texts = self.identifier.iter().filter_map(|e| e.to_str().ok());
        for text in texts.filter(|t| !t.is_ascii()) {
            if !dataset::has_letters(set, &text) {
                return None;
            }
        }
        let mut identifier = self.identifier.clone();
        let set = PrimitiveValue::from(set);
        identifier.put(DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, set));
        Some(identifier)
    }

    /// Ask for the value of these attributes.
    pub fn returning(mut self, tags: &[Tag]) -> Self {
        for &tag in tags {
            if self.identifier.get(tag).is_none() {
                self.put(tag, PrimitiveValue::Empty);
            }
        }
        self
    }

    pub fn level(&self) -> QueryLevel {
        self.level
    }

    fn put(&mut self, tag: Tag, value: PrimitiveValue) {
        let vr = StandardDataDictionary
            .by_tag(tag)
            .map_or(VR::UN, |e| e.vr.relaxed());
        self.identifier.put(DataElement::new(tag, vr, value));
    }

    /// Below the queried level, Study Root needs one UID for each level above.
    fn check(&self) -> Result<()> {
        let required: &[Tag] = match self.level {
            QueryLevel::Study => &[],
            QueryLevel::Series => &[tags::STUDY_INSTANCE_UID],
            QueryLevel::Image => &[tags::STUDY_INSTANCE_UID, tags::SERIES_INSTANCE_UID],
        };
        let is_uid = |tag: &Tag| {
            self.identifier
                .get(*tag)
                .and_then(|e| e.to_str().ok())
                .is_some_and(|v| uid::is_valid(uid::trim(&v)))
        };
        if required.iter().all(is_uid) {
            Ok(())
        } else {
            Err(Error::InvalidArgument(
                "series queries need a study UID, image queries also a series UID",
            ))
        }
    }
}

/// What to retrieve with C-MOVE or C-GET.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetrieveTarget {
    Study {
        study_uid: String,
    },
    Series {
        study_uid: String,
        series_uid: String,
    },
    Images {
        study_uid: String,
        series_uid: String,
        sop_instance_uids: Vec<String>,
    },
}

impl RetrieveTarget {
    fn identifier(&self) -> Result<InMemDicomObject> {
        let one = std::slice::from_ref::<String>;
        let (level, keys) = match self {
            Self::Study { study_uid } => (
                QueryLevel::Study,
                vec![(tags::STUDY_INSTANCE_UID, one(study_uid))],
            ),
            Self::Series {
                study_uid,
                series_uid,
            } => (
                QueryLevel::Series,
                vec![
                    (tags::STUDY_INSTANCE_UID, one(study_uid)),
                    (tags::SERIES_INSTANCE_UID, one(series_uid)),
                ],
            ),
            Self::Images {
                study_uid,
                series_uid,
                sop_instance_uids,
            } => (
                QueryLevel::Image,
                vec![
                    (tags::STUDY_INSTANCE_UID, one(study_uid)),
                    (tags::SERIES_INSTANCE_UID, one(series_uid)),
                    (tags::SOP_INSTANCE_UID, sop_instance_uids.as_slice()),
                ],
            ),
        };
        let mut query = Query::new(level);
        for (tag, uids) in keys {
            // An empty key would match everything.
            if uids.is_empty() || !uids.iter().all(|u| uid::is_valid(u)) {
                return Err(Error::InvalidArgument("retrieve needs valid UIDs"));
            }
            query.put(tag, PrimitiveValue::Strs(uids.iter().cloned().collect()));
        }
        Ok(query.identifier)
    }
}

/// Matches of a C-FIND.
#[derive(Clone)]
pub struct FindOutcome {
    pub matches: Vec<InMemDicomObject>,
    /// Final status. [`Status::CANCEL`] after a cancelled query, in which case
    /// the matches are those received before.
    pub status: Status,
}

impl fmt::Debug for FindOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FindOutcome")
            .field("matches", &self.matches.len())
            .field("status", &self.status)
            .finish()
    }
}

/// Sub-operation counters of C-MOVE and C-GET, where the peer sent them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SubOperations {
    pub remaining: Option<u16>,
    pub completed: Option<u16>,
    pub failed: Option<u16>,
    pub warning: Option<u16>,
}

impl SubOperations {
    fn from_response(rsp: &Command) -> Self {
        Self {
            remaining: rsp.get_u16(elem::REMAINING),
            completed: rsp.get_u16(elem::COMPLETED),
            failed: rsp.get_u16(elem::FAILED),
            warning: rsp.get_u16(elem::WARNING),
        }
    }
}

/// Final response of a C-MOVE or C-GET.
#[derive(Clone, Debug)]
pub struct RetrieveOutcome {
    pub status: Status,
    pub sub_operations: SubOperations,
    pub failed_instances: Vec<String>,
}

/// What to accept during a C-GET. With the uncompressed fallback, every SOP
/// class takes up to two of the 127 available presentation contexts.
#[derive(Clone, Debug)]
pub struct GetOptions {
    pub sop_classes: Vec<String>,
    /// Compressed transfer syntaxes to offer. May be empty.
    pub compressed: Vec<String>,
}

impl Default for GetOptions {
    fn default() -> Self {
        let owned = |list: &[&str]| list.iter().map(|&s| s.to_owned()).collect();
        Self {
            sop_classes: owned(uid::COMMON_STORAGE_CLASSES),
            compressed: owned(uid::COMMON_COMPRESSED),
        }
    }
}

impl DicomClient {
    /// C-FIND, collecting all matches, up to 100 000.
    pub async fn find(&self, query: &Query, cancel: &CancellationToken) -> Result<FindOutcome> {
        let mut matches = Vec::new();
        let status = self
            .find_each(
                query,
                |m| {
                    matches.push(m);
                    match matches.len() {
                        MAX_MATCHES => ControlFlow::Break(()),
                        _ => ControlFlow::Continue(()),
                    }
                },
                cancel,
            )
            .await?;
        Ok(FindOutcome { matches, status })
    }

    /// C-FIND, passing on each match as it arrives. `Break` cancels the query
    /// at the peer; matches which are already under way are then skipped.
    ///
    /// A cancelled query ends with [`Status::CANCEL`], or with
    /// [`Error::Cancelled`] if the peer does not confirm in time.
    pub async fn find_each(
        &self,
        query: &Query,
        mut on_match: impl FnMut(InMemDicomObject) -> ControlFlow<()> + Send,
        cancel: &CancellationToken,
    ) -> Result<Status> {
        query.check()?;
        let cancel = cancel.child_token();
        let contexts = vec![uncompressed_context(uid::STUDY_ROOT_FIND)];
        let mut assoc = self.associate(contexts, Vec::new(), &cancel).await?;
        let result = async {
            let context = assoc.context_for(uid::STUDY_ROOT_FIND)?;
            let request = Command::request(field::C_FIND_RQ, MESSAGE_ID, uid::STUDY_ROOT_FIND)
                .u16(elem::PRIORITY, 0);
            let set = self.config.character_set.as_deref();
            let coded = set.and_then(|set| query.with_letters_of(set));
            let identifier = coded.as_ref().unwrap_or(&query.identifier);
            self.send_request(&mut assoc, request, identifier, &cancel)
                .await?;
            let mut ctl = self.cancellable(&cancel, context.id);
            let until = Instant::now() + self.config.timeouts.query;
            loop {
                if Instant::now() >= until {
                    return Err(Error::Timeout(TimeoutKind::Response));
                }
                let rsp = assoc
                    .recv_response(&mut ctl, field::C_FIND_RQ, MESSAGE_ID)
                    .await?;
                let status = rsp.status()?;
                let data = if rsp.has_data_set()? {
                    let data = assoc.recv_dataset(context.id, MAX_IDENTIFIER, &mut ctl);
                    Some(data.await?)
                } else {
                    None
                };
                if !status.is_pending() {
                    return Ok(status);
                }
                let data = data.ok_or(ProtocolError::MalformedCommand)?;
                let object = dataset::decode_with(&data, &context.transfer_syntax, set)?;
                if !cancel.is_cancelled() && on_match(object).is_break() {
                    cancel.cancel();
                }
            }
        }
        .await;
        finish(assoc, result).await
    }

    /// C-MOVE to the node known to the peer as `destination_ae`, usually an
    /// [`crate::ScpServer`] of this application.
    pub async fn move_to(
        &self,
        target: &RetrieveTarget,
        destination_ae: &str,
        mut on_progress: impl FnMut(SubOperations) + Send,
        cancel: &CancellationToken,
    ) -> Result<RetrieveOutcome> {
        uid::check_ae(destination_ae)?;
        let identifier = target.identifier()?;
        let contexts = vec![uncompressed_context(uid::STUDY_ROOT_MOVE)];
        let mut assoc = self.associate(contexts, Vec::new(), cancel).await?;
        let result = async {
            let request = Command::request(field::C_MOVE_RQ, MESSAGE_ID, uid::STUDY_ROOT_MOVE)
                .u16(elem::PRIORITY, 0)
                .ae(elem::MOVE_DESTINATION, destination_ae);
            let context = self
                .send_request(&mut assoc, request, &identifier, cancel)
                .await?;
            let mut ctl = self.cancellable(cancel, context);
            loop {
                let rsp = assoc
                    .recv_response(&mut ctl, field::C_MOVE_RQ, MESSAGE_ID)
                    .await?;
                if let Some(outcome) =
                    retrieve_response(&mut assoc, context, &rsp, &mut ctl, &mut on_progress).await?
                {
                    return Ok(outcome);
                }
            }
        }
        .await;
        finish(assoc, result).await
    }

    /// C-GET: retrieve over this association into `storage`. Objects go
    /// through the same checks and the same `handler` as in the Store SCP.
    pub async fn get<H: StoreHandler>(
        &self,
        target: &RetrieveTarget,
        options: &GetOptions,
        storage: StorageConfig,
        handler: Arc<H>,
        mut on_progress: impl FnMut(SubOperations) + Send,
        cancel: &CancellationToken,
    ) -> Result<RetrieveOutcome> {
        let identifier = target.identifier()?;
        let mut contexts = vec![uncompressed_context(uid::STUDY_ROOT_GET)];
        for class in &options.sop_classes {
            contexts.push(uncompressed_context(class));
            if !options.compressed.is_empty() {
                contexts.push((class.clone(), options.compressed.clone()));
            }
        }
        if options.sop_classes.is_empty() || contexts.len() > MAX_CONTEXTS {
            return Err(Error::InvalidArgument(
                "the SOP classes for C-GET do not fit into 127 presentation contexts",
            ));
        }
        storage.prepare().await?;
        let receiver = Receiver::new(storage, handler);
        let mut assoc = self
            .associate(contexts, options.sop_classes.clone(), cancel)
            .await?;
        let result = async {
            let context = assoc.context_for(uid::STUDY_ROOT_GET)?.id;
            if !assoc
                .contexts()
                .iter()
                .any(|c| assoc.is_scp_for(&c.abstract_syntax))
            {
                return Err(Error::RoleNotAccepted);
            }
            let request = Command::request(field::C_GET_RQ, MESSAGE_ID, uid::STUDY_ROOT_GET)
                .u16(elem::PRIORITY, 0);
            self.send_request(&mut assoc, request, &identifier, cancel)
                .await?;
            let mut ctl = self.cancellable(cancel, context);
            loop {
                let (id, message) = assoc
                    .recv_command(&mut ctl)
                    .await?
                    .ok_or(ProtocolError::UnexpectedPdu)?;
                match message.command_field()? {
                    field::C_STORE_RQ => {
                        if !assoc.is_scp_for(&assoc.context(id)?.abstract_syntax) {
                            return Err(ProtocolError::UnexpectedCommand.into());
                        }
                        receiver.receive(&mut assoc, id, &message, &mut ctl).await?;
                    }
                    c if c & field::RESPONSE == 0 => {
                        answer_other(&mut assoc, id, &message, &mut ctl).await?;
                    }
                    _ => {
                        message.expect_response(field::C_GET_RQ, MESSAGE_ID)?;
                        if let Some(outcome) =
                            retrieve_response(&mut assoc, id, &message, &mut ctl, &mut on_progress)
                                .await?
                        {
                            return Ok(outcome);
                        }
                    }
                }
            }
        }
        .await;
        finish(assoc, result).await
    }

    fn cancellable<'a>(&self, token: &'a CancellationToken, context: u8) -> Ctl<'a> {
        Ctl::c_cancel(
            token,
            context,
            MESSAGE_ID,
            self.config.timeouts.cancel_grace,
        )
    }

    /// Send a request with its identifier and return the context id.
    async fn send_request(
        &self,
        assoc: &mut Association,
        request: Command,
        identifier: &InMemDicomObject,
        cancel: &CancellationToken,
    ) -> Result<u8> {
        let sop_class = request
            .get_uid(elem::AFFECTED_SOP_CLASS)
            .unwrap_or_default();
        let context = assoc.context_for(sop_class)?;
        let data = dataset::encode(identifier, &context.transfer_syntax)?;
        assoc
            .send_command(context.id, &request.with_data_set())
            .await?;
        let len = data.len() as u64;
        assoc
            .send_dataset(context.id, &mut data.as_slice(), len, Some(cancel))
            .await?;
        Ok(context.id)
    }
}

/// Handle a C-MOVE or C-GET response; the outcome if it is the final one.
async fn retrieve_response(
    assoc: &mut Association,
    context: u8,
    rsp: &Command,
    ctl: &mut Ctl<'_>,
    on_progress: &mut (dyn FnMut(SubOperations) + Send),
) -> Result<Option<RetrieveOutcome>> {
    let status = rsp.status()?;
    let mut failed_instances = Vec::new();
    if rsp.has_data_set()? {
        let data = assoc.recv_dataset(context, MAX_IDENTIFIER, ctl).await?;
        // The list is informative; the counters are what matters.
        if let Ok(object) = dataset::decode(&data, &assoc.context(context)?.transfer_syntax)
            && let Some(list) = object.get(tags::FAILED_SOP_INSTANCE_UID_LIST)
            && let Ok(list) = list.to_multi_str()
        {
            failed_instances = list
                .iter()
                .map(|u| uid::trim(u))
                .filter(|u| uid::is_valid(u))
                .map(str::to_owned)
                .collect();
        }
    }
    let sub_operations = SubOperations::from_response(rsp);
    on_progress(sub_operations);
    Ok((!status.is_pending()).then_some(RetrieveOutcome {
        status,
        sub_operations,
        failed_instances,
    }))
}
