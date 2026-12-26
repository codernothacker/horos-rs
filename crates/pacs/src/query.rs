//! Searches on several nodes at once, with C-FIND or over the web.

use std::collections::HashMap;
use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use dicom_core::Tag;
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;
use viewer_library::{StudyId, StudyQuery};
use viewer_net::{CancellationToken, Query, Status, uid};

use crate::condition::{self, Born, Condition, OwnKey};
use crate::error::{Error, Reason, Result};
use crate::model::*;
use crate::patient::{Copies, Filed, PatientKey};
use crate::service::Shared;
use crate::values;
use crate::wado::{self, Wanted};

/// Conditions that all have to hold. Blank ones do not count.
///
/// `*` and `?` stand for any text and any character. Without them the
/// patient name has to begin with the text, words of the description can be
/// anywhere, and the two numbers have to be equal. Whether upper and lower
/// case differ is up to the node.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StudySearch {
    /// Last name first. Spaces separate the parts of the name.
    pub patient_name: String,
    pub patient_id: String,
    /// `YYYYMMDD`.
    pub birth_date: Option<String>,
    pub born: Born,
    pub accession_number: String,
    pub description: String,
    /// As the name of the patient.
    pub referring_physician: String,
    /// Words, as in the description.
    pub institution: String,
    pub comments: String,
    /// As its number in [`viewer_library::StudyStatus::ALL`], which is what Horos asks for.
    pub status: Option<u8>,
    /// Any other attribute, and its value as the node has it.
    pub own: Option<(OwnKey, String)>,
    /// `YYYYMMDD`, included.
    pub date_from: Option<String>,
    /// `YYYYMMDD`, included.
    pub date_to: Option<String>,
    /// Any of these, such as `CT`. Empty for all.
    pub modalities: Vec<String>,
    /// Studies from each node. `None` for all.
    pub limit: Option<u32>,
}

impl StudySearch {
    /// Nothing in it makes the answer shorter: it asks for the whole archive.
    pub fn is_everything(&self) -> bool {
        let any = |text: &str| text.chars().all(|c| c.is_whitespace() || "*?^".contains(c));
        any(&self.patient_name)
            && any(&self.patient_id)
            && any(&self.accession_number)
            && any(&self.description)
            && any(&self.referring_physician)
            && any(&self.institution)
            && any(&self.comments)
            && self.status.is_none()
            && self.own.as_ref().is_none_or(|(_, value)| any(value))
            && self.birth_date.is_none()
            && self.date_from.is_none()
            && self.date_to.is_none()
            && self.modalities.is_empty()
    }
}

impl fmt::Debug for StudySearch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StudySearch { .. }")
    }
}

/// The same study in the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalCopy {
    pub study: StudyId,
    /// Objects of this study or series in the library.
    pub images: u32,
    /// Whether the node has as many. `None` when it did not tell, or when
    /// the library has mixed the series with others.
    pub complete: Option<bool>,
    /// The library has another name, ID or birth date for it.
    pub differs: bool,
    /// Too little is said, there or here, to be sure whose it is.
    pub unknown: bool,
}

impl LocalCopy {
    /// It can be shown as the study of this patient without a question.
    pub fn is_sure(&self) -> bool {
        !self.differs && !self.unknown
    }
}

/// Missing values are empty strings.
#[derive(Clone, PartialEq, Eq)]
pub struct StudyResult {
    pub study_instance_uid: String,
    /// `Family^Given`, see [`viewer_library::display_name`].
    pub patient_name: String,
    pub patient_id: String,
    pub patient_birth_date: String,
    pub patient_sex: String,
    pub study_date: String,
    pub study_time: String,
    pub study_id: String,
    pub description: String,
    pub accession_number: String,
    pub modalities: Vec<String>,
    pub referring_physician: String,
    pub institution: String,
    pub series_count: Option<u32>,
    pub image_count: Option<u32>,
    /// Of this patient, see [`PatientMatch::is_same_study`](crate::PatientMatch::is_same_study).
    pub local: Option<LocalCopy>,
    /// The library has this UID for somebody else.
    pub other_patient: bool,
    /// Different images that the library has with this UID, whoever they are of.
    pub all_images: u32,
    /// Conditions of the search that the answer does not show to hold.
    pub unchecked: Vec<Condition>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SeriesResult {
    pub study_instance_uid: String,
    pub series_instance_uid: String,
    pub modality: String,
    pub series_number: Option<i32>,
    pub description: String,
    pub date: String,
    pub time: String,
    pub image_count: Option<u32>,
    pub local: Option<LocalCopy>,
}

macro_rules! no_values {
    ($($t:ident)*) => {$(
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t))
                    .field("image_count", &self.image_count)
                    .field("local", &self.local)
                    .finish_non_exhaustive()
            }
        }
    )*};
}
no_values!(StudyResult SeriesResult);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryEnd {
    Complete,
    /// The node has more.
    LimitReached,
    Cancelled,
    Failed(Reason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryEvent {
    Study(NodeId, Box<StudyResult>),
    Series(NodeId, Box<SeriesResult>),
    /// Once for every node.
    NodeDone {
        node: NodeId,
        /// Rows sent before.
        rows: u32,
        /// Matches left out because they had no valid UID.
        unusable: u32,
        /// Conditions that the node has ignored, by some of its answers.
        unchecked: Vec<Condition>,
        end: QueryEnd,
    },
}

/// A running query. It is cancelled when this is dropped.
#[derive(Debug)]
pub struct QueryJob {
    /// Closed when all nodes are done.
    pub events: Receiver<QueryEvent>,
    cancel: CancellationToken,
}

impl QueryJob {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl QueryJob {
    pub(crate) fn token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for QueryJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// One value for matching: no list separators or control characters.
fn plain(text: &str) -> String {
    let text = text.trim().chars();
    text.map(|c| if c == '\\' || c.is_control() { '?' } else { c })
        .collect()
}

/// The parts of a name, the last name first. "doe john" is Doe^John on the node.
fn name_key(text: &str) -> String {
    let name = plain(text);
    match name.is_empty() || has_wildcard(&name) {
        true => name,
        false => name.split_whitespace().collect::<Vec<_>>().join("*") + "*",
    }
}

/// Words that may be anywhere.
fn words_key(text: &str) -> String {
    let text = plain(text);
    let words: Vec<_> = text.split_whitespace().collect();
    match words.is_empty() || has_wildcard(&text) {
        true => text,
        false => format!("*{}*", words.join("*")),
    }
}

fn has_wildcard(text: &str) -> bool {
    text.contains(['*', '?'])
}

fn date_range(from: Option<&str>, to: Option<&str>) -> Result<Option<String>> {
    let check = |date: Option<&str>| match date.map(str::trim) {
        None | Some("") => Ok(String::new()),
        Some(d) if d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()) => Ok(d.to_owned()),
        Some(_) => Err(Error::Invalid("a date has the form YYYYMMDD")),
    };
    let (from, to) = (check(from)?, check(to)?);
    Ok((!from.is_empty() || !to.is_empty()).then(|| format!("{from}-{to}")))
}

/// What has to hold, as C-FIND and QIDO-RS both understand it.
pub(crate) fn study_keys(search: &StudySearch) -> Result<Vec<(Tag, String)>> {
    let mut keys = Vec::new();
    let mut add = |tag, value: String| {
        if !value.is_empty() {
            keys.push((tag, value));
        }
    };
    add(tags::PATIENT_NAME, name_key(&search.patient_name));
    add(tags::PATIENT_ID, plain(&search.patient_id));
    add(tags::ACCESSION_NUMBER, plain(&search.accession_number));
    add(tags::STUDY_DESCRIPTION, words_key(&search.description));
    let physician = name_key(&search.referring_physician);
    add(tags::REFERRING_PHYSICIAN_NAME, physician);
    add(tags::INSTITUTION_NAME, words_key(&search.institution));
    add(condition::STUDY_COMMENTS, words_key(&search.comments));
    let status = search.status.map(|s| s.to_string());
    add(
        condition::INTERPRETATION_STATUS_ID,
        status.unwrap_or_default(),
    );
    let born = search.birth_date.as_deref();
    if let Some(born) = born.filter(|b| !b.trim().is_empty()) {
        date_range(Some(born), None)?;
        let born = born.trim();
        let days = match search.born {
            Born::On => born.to_owned(),
            Born::Before => format!("-{born}"),
            Born::After => format!("{born}-"),
        };
        add(tags::PATIENT_BIRTH_DATE, days);
    }
    let dates = date_range(search.date_from.as_deref(), search.date_to.as_deref())?;
    add(tags::STUDY_DATE, dates.unwrap_or_default());
    // Only one value can be asked for. The rows are checked here as well.
    if let [one] = search.modalities.as_slice() {
        add(tags::MODALITIES_IN_STUDY, plain(one).to_uppercase());
    }
    if let Some((key, value)) = &search.own {
        let value = plain(value);
        if !value.is_empty() {
            condition::add_own(&mut keys, *key, value)?;
        }
    }
    Ok(keys)
}

/// The same question in both ways.
struct Asked {
    query: Query,
    wanted: Wanted,
}

impl Asked {
    fn studies(keys: Vec<(Tag, String)>) -> Self {
        let query = keys.iter().fold(Query::studies(), |query, (tag, value)| {
            query.matching(*tag, value)
        });
        Self {
            query,
            wanted: Wanted { study: None, keys },
        }
    }

    fn series(study_uid: &str) -> Self {
        Self {
            query: Query::series(study_uid),
            wanted: Wanted {
                study: Some(study_uid.to_owned()),
                keys: Vec::new(),
            },
        }
    }
}

fn number(object: &InMemDicomObject, tag: Tag) -> Option<u32> {
    values::text(object, tag).parse().ok()
}

/// Longer than any value that means something: a name has 3 x 64 characters.
const LONGEST: usize = 256;
/// More kinds of images than any study has.
const MOST_MODALITIES: usize = 32;

/// Nobody looks at more than the beginning.
fn cut(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(LONGEST) {
        text.truncate(end);
        text.push('\u{2026}');
        text.shrink_to_fit();
    }
    text
}

fn study_row(object: &InMemDicomObject) -> Option<StudyResult> {
    let text = |tag| cut(values::text(object, tag));
    // The patient is compared by these, so half of one is worse than none.
    let who = [
        tags::PATIENT_NAME,
        tags::PATIENT_ID,
        tags::PATIENT_BIRTH_DATE,
    ];
    if who.map(text).iter().any(|t| t.ends_with('\u{2026}')) {
        return None;
    }
    let study_instance_uid = text(tags::STUDY_INSTANCE_UID);
    let modalities = object.get(tags::MODALITIES_IN_STUDY);
    let modalities = modalities.and_then(|e| e.to_multi_str().ok());
    uid::is_valid(&study_instance_uid).then(|| StudyResult {
        study_instance_uid,
        patient_name: text(tags::PATIENT_NAME),
        patient_id: text(tags::PATIENT_ID),
        patient_birth_date: text(tags::PATIENT_BIRTH_DATE),
        patient_sex: text(tags::PATIENT_SEX),
        study_date: text(tags::STUDY_DATE),
        study_time: text(tags::STUDY_TIME),
        study_id: text(tags::STUDY_ID),
        description: text(tags::STUDY_DESCRIPTION),
        accession_number: text(tags::ACCESSION_NUMBER),
        modalities: modalities
            .iter()
            .flat_map(|list| list.iter())
            .map(|m| m.trim_matches([' ', '\0']).to_uppercase())
            .filter(|m| (1..=16).contains(&m.len()))
            .take(MOST_MODALITIES)
            .collect(),
        referring_physician: text(tags::REFERRING_PHYSICIAN_NAME),
        institution: text(tags::INSTITUTION_NAME),
        series_count: number(object, tags::NUMBER_OF_STUDY_RELATED_SERIES),
        image_count: number(object, tags::NUMBER_OF_STUDY_RELATED_INSTANCES),
        local: None,
        other_patient: false,
        all_images: 0,
        unchecked: Vec::new(),
    })
}

fn series_row(object: &InMemDicomObject, study_uid: &str) -> Option<SeriesResult> {
    let text = |tag| cut(values::text(object, tag));
    let series_instance_uid = text(tags::SERIES_INSTANCE_UID);
    uid::is_valid(&series_instance_uid).then(|| SeriesResult {
        study_instance_uid: study_uid.to_owned(),
        series_instance_uid,
        modality: text(tags::MODALITY),
        series_number: text(tags::SERIES_NUMBER).parse().ok(),
        description: text(tags::SERIES_DESCRIPTION),
        date: text(tags::SERIES_DATE),
        time: text(tags::SERIES_TIME),
        image_count: number(object, tags::NUMBER_OF_SERIES_RELATED_INSTANCES),
        local: None,
    })
}

/// What the library has, by Series Instance UID.
type Local = HashMap<String, LocalCopy>;

fn compared(local: Option<&LocalCopy>, count: Option<u32>) -> Option<LocalCopy> {
    local.map(|l| LocalCopy {
        complete: l.complete.and(count).map(|n| n == l.images),
        ..*l
    })
}

/// By Study Instance UID. Several patients can have the same one.
fn local_studies(shared: &Shared) -> viewer_library::Result<HashMap<String, Vec<Filed>>> {
    let mut out: HashMap<String, Vec<Filed>> = HashMap::new();
    let all = StudyQuery {
        separate: true,
        ..StudyQuery::default()
    };
    for row in shared.library.studies(&all)?.rows {
        let filed = Filed::from(&row);
        if let Some(uid) = row.study_instance_uid {
            out.entry(uid).or_default().push(filed);
        }
    }
    for same in out.values_mut() {
        Filed::compare(&shared.library, same)?;
    }
    Ok(out)
}

fn local_series(
    shared: &Shared,
    study_uid: &str,
    patient: Option<&PatientKey>,
) -> viewer_library::Result<Local> {
    let mut out = Local::new();
    let filed = Copies::filed(&shared.library, study_uid)?;
    let copies = Copies::of(&filed, patient);
    let Some(study) = copies.own else {
        return Ok(out);
    };
    let own = shared.library.series(study)?.into_iter();
    for row in own.filter(|r| r.merged_from.is_none()) {
        let mixed = row.series_instance_uids.len() > 1;
        for uid in row.series_instance_uids {
            let copy = out.entry(uid).or_insert(LocalCopy {
                study,
                images: 0,
                complete: Some(true),
                differs: copies.differs,
                unknown: copies.unknown,
            });
            copy.images += row.image_count;
            if mixed {
                copy.complete = None;
            }
        }
    }
    Ok(out)
}

pub(crate) fn studies(
    shared: &Arc<Shared>,
    nodes: &[NodeId],
    search: &StudySearch,
    wanted: impl Fn(&StudyResult) -> bool + Send + Sync + 'static,
) -> Result<QueryJob> {
    let also = wanted;
    let keys = study_keys(search)?;
    let optional = condition::optional(&keys, search.own.as_ref().map(|o| o.0));
    let query = Asked::studies(keys);
    let mut wanted: Vec<_> = search.modalities.iter().map(|m| plain(m)).collect();
    wanted.iter_mut().for_each(|m| *m = m.to_uppercase());
    let library = shared.clone();
    let read = move || local_studies(&library);
    start(
        shared,
        nodes,
        query,
        search.limit,
        read,
        move |object, local| {
            let Some(mut row) = study_row(object) else {
                return Match::Unusable;
            };
            // Some nodes ignore this condition.
            let any = |m: &String| wanted.contains(m);
            if !wanted.is_empty() && !row.modalities.is_empty() && !row.modalities.iter().any(any) {
                return Match::Other;
            }
            row.unchecked = condition::unchecked(&optional, object);
            if !also(&row) {
                return Match::Other;
            }
            let filed = local.get(&row.study_instance_uid);
            let copies = filed.map(|f| Copies::of(f, Some(&PatientKey::of(&row))));
            let copies = copies.unwrap_or_default();
            row.local = copies.local(row.image_count);
            row.other_patient = copies.other_patient;
            row.all_images = copies.all_images;
            Match::Row(Found::Study(Box::new(row)))
        },
    )
}

pub(crate) fn series(
    shared: &Arc<Shared>,
    node: NodeId,
    study_uid: &str,
    patient: Option<&PatientKey>,
) -> Result<QueryJob> {
    if !uid::is_valid(study_uid) {
        return Err(Error::Invalid("this is not a Study Instance UID"));
    }
    let query = Asked::series(study_uid);
    let (library, study) = (shared.clone(), study_uid.to_owned());
    let study_uid = study.clone();
    let patient = patient.cloned();
    let read = move || local_series(&library, &study, patient.as_ref());
    start(shared, &[node], query, None, read, move |object, local| {
        let Some(mut row) = series_row(object, &study_uid) else {
            return Match::Unusable;
        };
        row.local = compared(local.get(&row.series_instance_uid), row.image_count);
        Match::Row(Found::Series(Box::new(row)))
    })
}

/// Answers of one node that are looked at, for a search without a limit, too.
const MOST_MATCHES: u32 = if cfg!(test) { 300 } else { 50_000 };

enum Found {
    Study(Box<StudyResult>),
    Series(Box<SeriesResult>),
}

enum Match {
    Row(Found),
    /// Not asked for.
    Other,
    Unusable,
}

fn start<L: Default + Send + Sync + 'static>(
    shared: &Arc<Shared>,
    nodes: &[NodeId],
    asked: Asked,
    limit: Option<u32>,
    read_local: impl FnOnce() -> viewer_library::Result<L> + Send + 'static,
    convert: impl Fn(&InMemDicomObject, &L) -> Match + Send + Sync + 'static,
) -> Result<QueryJob> {
    let mut chosen: Vec<Node> = Vec::new();
    for id in nodes {
        let node = shared.db.node(*id)?;
        if !node.config.for_query {
            return Err(Error::Invalid("this node is not used for queries"));
        }
        if chosen.iter().all(|n| n.id != node.id) {
            chosen.push(node);
        }
    }
    let (sender, events) = channel();
    let cancel = shared.stop.child_token();
    let spawner = shared;
    let asked = Arc::new(asked);
    let (convert, shared, token) = (Arc::new(convert), shared.clone(), cancel.clone());
    spawner.spawn(async move {
        // Rows without the flag are better than none.
        let local = spawn_blocking(read_local).await;
        let local = Arc::new(local.ok().and_then(Result::ok).unwrap_or_default());
        for node in chosen {
            let (shared, asked) = (shared.clone(), asked.clone());
            let (convert, local) = (convert.clone(), local.clone());
            let (sender, cancel) = (sender.clone(), token.clone());
            shared.tasks.clone().spawn(async move {
                let convert = |object: &InMemDicomObject| convert(object, &local);
                ask(&shared, &node, &asked, limit, &convert, &sender, &cancel).await;
            });
        }
    });
    Ok(QueryJob { events, cancel })
}

async fn ask(
    shared: &Arc<Shared>,
    node: &Node,
    asked: &Asked,
    limit: Option<u32>,
    convert: &(dyn Fn(&InMemDicomObject) -> Match + Send + Sync),
    sender: &Sender<QueryEvent>,
    cancel: &CancellationToken,
) {
    let (mut rows, mut unusable, mut more) = (0u32, 0u32, false);
    // Also those that are left out, as a node could go on with them for ever.
    let mut seen = 0u32;
    let mut unchecked: Vec<Condition> = Vec::new();
    let end = async {
        let mut on_match = |object: Option<InMemDicomObject>| {
            seen += 1;
            if seen > MOST_MATCHES {
                more = true;
                return ControlFlow::Break(());
            }
            match object.map_or(Match::Unusable, |o| convert(&o)) {
                Match::Other => {}
                Match::Unusable => unusable += 1,
                Match::Row(_) if limit.is_some_and(|l| rows >= l) => {
                    more = true;
                    return ControlFlow::Break(());
                }
                Match::Row(found) => {
                    rows += 1;
                    let event = match found {
                        Found::Study(row) => {
                            for one in &row.unchecked {
                                if !unchecked.contains(one) {
                                    unchecked.push(*one);
                                }
                            }
                            QueryEvent::Study(node.id, row)
                        }
                        Found::Series(row) => QueryEvent::Series(node.id, row),
                    };
                    if sender.send(event).is_err() {
                        return ControlFlow::Break(());
                    }
                }
            }
            ControlFlow::Continue(())
        };
        if let Some(web) = node.config.web_query() {
            let found = wado::find_each(web, &asked.wanted, limit, on_match, cancel).await;
            let (status, others) = found?;
            more |= others;
            return Ok(status);
        }
        let client = shared.client(&node.config).await?;
        let on_match = |object| on_match(Some(object));
        let status = client.find_each(&asked.query, on_match, cancel).await;
        status.map_err(|e| Reason::of(&e))
    }
    .await;
    let end = match end {
        // Also when the node did not confirm in time.
        _ if more => QueryEnd::LimitReached,
        Ok(Status::SUCCESS) => QueryEnd::Complete,
        Err(Reason::Cancelled) => QueryEnd::Cancelled,
        // Unless the node has stopped by itself.
        Ok(Status::CANCEL) if cancel.is_cancelled() => QueryEnd::Cancelled,
        Ok(status) => QueryEnd::Failed(Reason::Answer(status.code())),
        Err(_) if cancel.is_cancelled() => QueryEnd::Cancelled,
        Err(reason) => QueryEnd::Failed(reason),
    };
    let reason = match end {
        QueryEnd::Complete | QueryEnd::LimitReached => None,
        QueryEnd::Cancelled => Some(Reason::Cancelled),
        QueryEnd::Failed(reason) => Some(reason),
    };
    let counts = ActivityCounts {
        ok: rows,
        failed: matches!(end, QueryEnd::Failed(_)).into(),
        ..Default::default()
    };
    let name = Some(node.config.name.as_str());
    shared.log(name, ActivityKind::Query, counts, reason);
    let _ = sender.send(QueryEvent::NodeDone {
        node: node.id,
        rows,
        unusable,
        unchecked,
        end,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_range(None, Some(" ")).unwrap(), None);
        let range = date_range(Some("20240101"), None).unwrap();
        assert_eq!(range.as_deref(), Some("20240101-"));
        let range = date_range(Some("20240101"), Some("20241231")).unwrap();
        assert_eq!(range.as_deref(), Some("20240101-20241231"));
        assert!(date_range(Some("2024"), None).is_err());
        assert!(date_range(Some("20240101-2025"), None).is_err());
    }
}
