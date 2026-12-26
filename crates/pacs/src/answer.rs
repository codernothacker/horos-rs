//! What other nodes find here and can fetch: the [`Archive`] of the listener.
//!
//! Everything is as the files say. Studies that are shown as one here are those that they were
//! made as, and so are series.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, ToSocketAddrs};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use viewer_library::{
    DateRange, ObjectRow, StudyFilter, StudyId, StudyQuery, StudyRow, StudySort, StudyStatus,
};
use viewer_net::{
    Archive, Caller, CancellationToken, DicomClient, Files, Key, Level, Match, Question, Root,
    Served, ServedEvent, Status, Transcoder,
};

use crate::compress::Convert;
use crate::condition::{INTERPRETATION_STATUS_ID, STUDY_COMMENTS};
use crate::error::{Reason, Result};
use crate::matching::{is_open, is_sound, matches, pieces, range};
use crate::model::{ActivityCounts, ActivityKind, Node};
use crate::service::Shared;

/// Studies that are read at a time.
const PAGE: u32 = 200;

pub(crate) struct Answers {
    pub shared: Arc<Shared>,
    /// Others get in as well, because they send.
    pub receives: bool,
}

/// Whether the node is at this address. Looks up its name, so it may take a while.
fn is_at(node: &Node, address: IpAddr) -> bool {
    let host = node.config.host.trim_matches(['[', ']']);
    let address = address.to_canonical();
    match host.parse::<IpAddr>() {
        Ok(ip) => ip.to_canonical() == address,
        Err(_) => (host, node.config.port)
            .to_socket_addrs()
            .is_ok_and(|mut all| all.any(|a| a.ip().to_canonical() == address)),
    }
}

/// Those with this AE title. One without a DICOM connection has none.
fn titled<'a>(nodes: &'a [Node], ae_title: &str) -> Vec<&'a Node> {
    let titled = |n: &&Node| !n.config.is_web_only() && n.config.ae_title.trim() == ae_title.trim();
    nodes.iter().filter(titled).collect()
}

impl Answers {
    /// The node that the caller is, by its title **and** its address.
    fn node(&self, caller: &Caller) -> Option<Node> {
        let nodes = self.shared.db.nodes().ok()?;
        let mut all = titled(&nodes, &caller.ae_title).into_iter();
        all.find(|n| is_at(n, caller.address.ip())).cloned()
    }

    fn each_study(
        &self,
        question: &Question,
        each: &mut dyn FnMut(&StudyRow) -> ControlFlow<()>,
    ) -> Result<()> {
        let library = &self.shared.library;
        let exact = question.root == Root::Patient && question.level != Level::Patient;
        let mut each = |row: &StudyRow| {
            let theirs = question.value(tags::PATIENT_ID).trim() == row.patient_id.trim();
            // Without a UID nobody could ask for what is in it.
            if row.study_instance_uid.is_none() || exact && !theirs {
                return ControlFlow::Continue(());
            }
            each(row)
        };
        let uids = question.list(tags::STUDY_INSTANCE_UID);
        if !uids.is_empty() && uids != ["*"] {
            let uids: HashSet<&str> = uids.into_iter().collect();
            for uid in uids {
                for row in library.studies_by_study_instance_uid(uid)? {
                    let Some(row) = library.separate_study(row.id)? else {
                        continue;
                    };
                    if each(&row).is_break() {
                        return Ok(());
                    }
                }
            }
            return Ok(());
        }
        // The library finds at least these, and `matches` decides.
        let word = |tag| pieces(question.value(tag));
        let days = range(VR::DA, question.value(tags::STUDY_DATE));
        let end = |day: String| Some(day).filter(|d| !d.is_empty());
        let mut query = StudyQuery {
            filter: StudyFilter {
                patient_name: word(tags::PATIENT_NAME),
                patient_id: word(tags::PATIENT_ID),
                accession_number: word(tags::ACCESSION_NUMBER),
                description: word(tags::STUDY_DESCRIPTION),
                study_date: days.map(|(from, to)| DateRange::Between {
                    from: end(from),
                    to: end(to),
                }),
                ..StudyFilter::default()
            },
            // What is added meanwhile comes last, and moves nothing.
            sort: StudySort::DateAdded,
            descending: false,
            limit: Some(PAGE),
            separate: true,
            ..StudyQuery::default()
        };
        loop {
            let rows = library.studies(&query)?.rows;
            for row in &rows {
                if each(row).is_break() {
                    return Ok(());
                }
            }
            if rows.len() < PAGE as usize {
                return Ok(());
            }
            query.offset += PAGE;
        }
    }

    fn search(
        &self,
        question: &Question,
        found: &mut dyn FnMut(Match) -> ControlFlow<()>,
        stop: &CancellationToken,
    ) -> Result<()> {
        let ae_title = self.shared.db.settings()?.ae_title;
        let mut patients = HashSet::new();
        let mut result = Ok(());
        let mut one = |study: &StudyRow| -> Result<ControlFlow<()>> {
            let mut tell = |about: &About| match about.fits(question) {
                true => found(about.answer(question, &ae_title)),
                false => ControlFlow::Continue(()),
            };
            let mut about = About::of(question.level, study);
            if question.level == Level::Patient {
                let nobody = study.patient_id.trim().is_empty();
                // As the files say: here `study.patient` is one for all that the user has joined.
                let who = [
                    &study.patient_name,
                    &study.patient_id,
                    &study.patient_birth_date,
                ];
                if nobody || !patients.insert(who.map(String::clone)) {
                    return Ok(ControlFlow::Continue(()));
                }
                return Ok(tell(&about));
            }
            // What the study says decides first, as it takes no further work.
            if !about.fits(question) {
                return Ok(ControlFlow::Continue(()));
            }
            let counts = [
                tags::NUMBER_OF_STUDY_RELATED_SERIES,
                tags::NUMBER_OF_STUDY_RELATED_INSTANCES,
            ];
            let counted = question.keys.iter().any(|k| counts.contains(&k.tag));
            if question.level == Level::Study && !counted {
                return Ok(tell(&about));
            }
            let objects = self.shared.library.objects(study.id)?;
            let of_series = |o: &ObjectRow| o.series_instance_uid.clone();
            let mut series: Vec<(String, u32)> = Vec::new();
            for object in &objects {
                match series
                    .last_mut()
                    .filter(|s| s.0 == object.series_instance_uid)
                {
                    Some(series) => series.1 += 1,
                    None => series.push((of_series(object), 1)),
                }
            }
            about.in_study = Some((series.len(), objects.len()));
            if question.level == Level::Study {
                return Ok(tell(&about));
            }
            let sizes: HashMap<_, _> = series.into_iter().collect();
            let mut before = None;
            for object in &objects {
                let same = before == Some(&object.series_instance_uid);
                before = Some(&object.series_instance_uid);
                if same && question.level == Level::Series {
                    continue;
                }
                let size = sizes.get(&object.series_instance_uid);
                about.object = Some((object, size.copied().unwrap_or_default()));
                if stop.is_cancelled() || tell(&about).is_break() {
                    return Ok(ControlFlow::Break(()));
                }
            }
            Ok(ControlFlow::Continue(()))
        };
        self.each_study(question, &mut |study| {
            if stop.is_cancelled() {
                return ControlFlow::Break(());
            }
            one(study).unwrap_or_else(|e| {
                result = Err(e);
                ControlFlow::Break(())
            })
        })?;
        result
    }

    fn paths(&self, question: &Question) -> Result<Vec<PathBuf>> {
        let mut studies: Vec<StudyId> = Vec::new();
        let level = question.level;
        self.each_study(question, &mut |study| {
            let theirs = question.value(tags::PATIENT_ID).trim() == study.patient_id.trim();
            // As in Horos a name counts as well, where the request has one.
            let fits = About::of(Level::Patient, study).fits(question);
            if fits && (level != Level::Patient || theirs) {
                studies.push(study.id);
            }
            ControlFlow::Continue(())
        })?;
        let wanted = |tag, at: Level| match level >= at {
            true => question.list(tag).into_iter().collect(),
            false => HashSet::new(),
        };
        let series = wanted(tags::SERIES_INSTANCE_UID, Level::Series);
        let images = wanted(tags::SOP_INSTANCE_UID, Level::Image);
        let among = |all: &HashSet<&str>, uid: &str| all.is_empty() || all.contains(uid);
        let mut paths = Vec::new();
        for study in studies {
            let objects = self.shared.library.objects(study)?;
            let objects = objects.iter().filter(|o| {
                among(&series, &o.series_instance_uid) && among(&images, &o.sop_instance_uid)
            });
            let objects: Vec<_> = objects.collect();
            if objects.is_empty() {
                continue;
            }
            let files = self.shared.library.study_files(study)?.into_iter();
            let mut files: HashMap<_, _> = files.map(|f| (f.image, f.path)).collect();
            paths.extend(objects.iter().filter_map(|o| files.remove(&o.image)));
        }
        Ok(paths)
    }
}

impl Archive for Answers {
    fn knows(&self, caller: &Caller) -> bool {
        let known = self.node(caller).is_some();
        // Otherwise it may be one that sends, see `turned_away`.
        if !known && !self.receives {
            self.turned_away(caller);
        }
        known
    }

    fn turned_away(&self, _: &Caller) {
        // Its title is whatever it says, so it is not written down.
        let counts = ActivityCounts {
            failed: 1,
            ..ActivityCounts::default()
        };
        let reason = Some(Reason::UnknownNode);
        self.shared.log(None, ActivityKind::Answer, counts, reason);
    }

    fn find(
        &self,
        _: &Caller,
        question: &Question,
        found: &mut dyn FnMut(Match) -> ControlFlow<()>,
        stop: &CancellationToken,
    ) -> Status {
        let sound = |k: &Key| standard(k.tag).is_none_or(|vr| is_sound(vr, &k.value));
        if !question.keys.iter().all(sound) {
            return Status::DATASET_MISMATCH;
        }
        match self.search(question, found, stop) {
            Ok(()) => Status::SUCCESS,
            Err(e) => {
                tracing::error!("a search could not be answered: {e}");
                Status::PROCESSING_FAILURE
            }
        }
    }

    fn files(&self, _: &Caller, question: &Question) -> std::result::Result<Files, Status> {
        let hold = Box::new(self.shared.library.hold_files());
        let paths = self.paths(question).map_err(|e| {
            tracing::error!("a retrieve could not be answered: {e}");
            Status::PROCESSING_FAILURE
        })?;
        Ok(Files { paths, hold })
    }

    fn destination(
        &self,
        caller: &Caller,
        ae_title: &str,
    ) -> std::result::Result<DicomClient, Status> {
        let nodes = self.shared.db.nodes();
        let nodes = nodes.map_err(|_| Status::PROCESSING_FAILURE)?;
        let mut all = titled(&nodes, ae_title);
        all.retain(|n| n.config.for_send);
        // Of several with one title the one that asks. Any other would be a guess, and somebody
        // else would get the images.
        let node = match all.as_slice() {
            [node] => *node,
            several => {
                let mut here = several.iter().filter(|n| is_at(n, caller.address.ip()));
                match (here.next(), here.next()) {
                    (Some(node), None) => *node,
                    _ => return Err(Status::MOVE_DESTINATION_UNKNOWN),
                }
            }
        };
        let client = self.shared.client_now(&node.config);
        client.map_err(|_| Status::CANNOT_PERFORM_SUBOPERATIONS)
    }

    fn transcoder(&self) -> Option<Arc<dyn Transcoder>> {
        Some(Arc::new(Convert))
    }

    fn served(&self, caller: &Caller, event: ServedEvent) {
        let kind = match event.what {
            Served::Find => ActivityKind::Answer,
            Served::Move | Served::Get => ActivityKind::Deliver,
        };
        let reason = match event.status {
            None => Some(Reason::ConnectionLost),
            Some(Status::SUCCESS) => None,
            Some(Status::CANCEL) => Some(Reason::Cancelled),
            Some(Status::MOVE_DESTINATION_UNKNOWN) => Some(Reason::UnknownDestination),
            Some(Status::OUT_OF_RESOURCES | Status::CANNOT_COUNT_MATCHES) => {
                Some(Reason::TooMuchAsked)
            }
            Some(Status::WARNING | Status::CANNOT_PERFORM_SUBOPERATIONS) => Some(Reason::NotSent),
            Some(_) => Some(Reason::NotAnswered),
        };
        let counts = ActivityCounts {
            ok: event.done,
            failed: event.failed.max(reason.is_some().into()),
            ..ActivityCounts::default()
        };
        let node = self.node(caller).map(|n| n.config.name);
        self.shared.log(node.as_deref(), kind, counts, reason);
    }
}

/// The VR of what is known here.
fn standard(tag: Tag) -> Option<VR> {
    Some(match tag {
        tags::PATIENT_NAME | tags::REFERRING_PHYSICIAN_NAME | tags::PERFORMING_PHYSICIAN_NAME => {
            VR::PN
        }
        tags::PATIENT_ID
        | tags::STUDY_DESCRIPTION
        | tags::INSTITUTION_NAME
        | tags::SERIES_DESCRIPTION
        | tags::PROTOCOL_NAME => VR::LO,
        tags::PATIENT_BIRTH_DATE | tags::STUDY_DATE | tags::SERIES_DATE => VR::DA,
        tags::STUDY_TIME | tags::SERIES_TIME => VR::TM,
        tags::PATIENT_SEX
        | tags::MODALITIES_IN_STUDY
        | tags::MODALITY
        | tags::INSTANCE_AVAILABILITY
        | INTERPRETATION_STATUS_ID => VR::CS,
        tags::STUDY_INSTANCE_UID
        | tags::SERIES_INSTANCE_UID
        | tags::SOP_INSTANCE_UID
        | tags::SOP_CLASS_UID => VR::UI,
        tags::ACCESSION_NUMBER | tags::STUDY_ID => VR::SH,
        STUDY_COMMENTS | tags::IMAGE_COMMENTS => VR::LT,
        tags::SERIES_NUMBER
        | tags::INSTANCE_NUMBER
        | tags::NUMBER_OF_FRAMES
        | tags::NUMBER_OF_STUDY_RELATED_SERIES
        | tags::NUMBER_OF_STUDY_RELATED_INSTANCES
        | tags::NUMBER_OF_SERIES_RELATED_INSTANCES => VR::IS,
        tags::ROWS | tags::COLUMNS => VR::US,
        tags::RETRIEVE_AE_TITLE => VR::AE,
        _ => return None,
    })
}

/// One thing that may be found.
struct About<'a> {
    level: Level,
    study: &'a StudyRow,
    /// Its series and objects, where they are counted.
    in_study: Option<(usize, usize)>,
    /// With the number of objects in its series.
    object: Option<(&'a ObjectRow, u32)>,
}

impl<'a> About<'a> {
    fn of(level: Level, study: &'a StudyRow) -> Self {
        Self {
            level,
            study,
            in_study: None,
            object: None,
        }
    }

    /// `None` when that is not known here, or not at this level.
    fn values(&self, tag: Tag) -> Option<Vec<String>> {
        let s = self.study;
        let one = |v: &String| Some(vec![v.clone()]);
        match tag {
            tags::PATIENT_NAME => return one(&s.patient_name),
            tags::PATIENT_ID => return one(&s.patient_id),
            tags::PATIENT_BIRTH_DATE => return one(&s.patient_birth_date),
            tags::PATIENT_SEX => return one(&s.patient_sex),
            tags::INSTANCE_AVAILABILITY if self.level > Level::Patient => {
                return Some(vec!["ONLINE".into()]);
            }
            _ if self.level == Level::Patient => return None,
            _ => {}
        }
        if let Some((o, in_series)) = self.object {
            let image = self.level == Level::Image;
            let number = |n: Option<i32>| Some(n.map(|n| n.to_string()).into_iter().collect());
            match tag {
                tags::MODALITY => return one(&o.modality),
                tags::SERIES_INSTANCE_UID => return one(&o.series_instance_uid),
                tags::SERIES_NUMBER => return number(o.series_number),
                tags::SERIES_DESCRIPTION => return one(&o.series_description),
                tags::PROTOCOL_NAME => return one(&o.protocol),
                tags::SERIES_DATE => return one(&o.series_date),
                tags::SERIES_TIME => return one(&o.series_time),
                tags::NUMBER_OF_SERIES_RELATED_INSTANCES => {
                    return Some(vec![in_series.to_string()]);
                }
                tags::SOP_INSTANCE_UID if image => return one(&o.sop_instance_uid),
                tags::SOP_CLASS_UID if image => return one(&o.sop_class_uid),
                tags::INSTANCE_NUMBER if image => return number(o.instance_number),
                tags::NUMBER_OF_FRAMES | tags::ROWS | tags::COLUMNS if image => {
                    let n = match tag {
                        tags::ROWS => o.rows,
                        tags::COLUMNS => o.columns,
                        _ => o.frames,
                    };
                    // Reports have none.
                    return Some((n > 0).then(|| n.to_string()).into_iter().collect());
                }
                _ => {}
            }
        }
        match tag {
            tags::STUDY_INSTANCE_UID => Some(s.study_instance_uid.iter().cloned().collect()),
            tags::STUDY_DATE => one(&s.study_date),
            tags::STUDY_TIME => one(&s.study_time),
            tags::STUDY_ID => one(&s.study_id),
            tags::STUDY_DESCRIPTION => one(&s.description),
            tags::ACCESSION_NUMBER => one(&s.accession_number),
            tags::REFERRING_PHYSICIAN_NAME => one(&s.referring_physician),
            tags::PERFORMING_PHYSICIAN_NAME => one(&s.performing_physician),
            tags::INSTITUTION_NAME => one(&s.institution),
            STUDY_COMMENTS | tags::IMAGE_COMMENTS => one(&s.comment),
            INTERPRETATION_STATUS_ID => {
                let at = StudyStatus::ALL.iter().position(|a| *a == s.status);
                Some(at.map(|n| n.to_string()).into_iter().collect())
            }
            tags::MODALITIES_IN_STUDY => Some(s.modalities.clone()),
            // Not of a study, but many ask so.
            tags::MODALITY if self.level == Level::Study => Some(s.modalities.clone()),
            tags::NUMBER_OF_STUDY_RELATED_SERIES => Some(vec![self.in_study?.0.to_string()]),
            tags::NUMBER_OF_STUDY_RELATED_INSTANCES => Some(vec![self.in_study?.1.to_string()]),
            _ => None,
        }
    }

    /// What is not known here, or not yet, counts as if it had not been asked for. The status of
    /// the answer says so.
    fn fits(&self, question: &Question) -> bool {
        question.keys.iter().all(|key| {
            let (Some(vr), Some(values)) = (standard(key.tag), self.values(key.tag)) else {
                return true;
            };
            matches(vr, &key.value, &values)
        })
    }

    fn answer(&self, question: &Question, ae_title: &str) -> Match {
        let mut complete = true;
        let mut all: Vec<(Tag, VR, String)> = Vec::new();
        let mut put = |tag, vr, value| {
            if !all.iter().any(|a| a.0 == tag) {
                all.push((tag, vr, value));
            }
        };
        put(
            tags::QUERY_RETRIEVE_LEVEL,
            VR::CS,
            self.level.as_str().into(),
        );
        put(tags::RETRIEVE_AE_TITLE, VR::AE, ae_title.trim().into());
        for key in &question.keys {
            // A comma is no separator in DICOM, but a backslash in a text would be one.
            let value = |tag| {
                let values = self.values(tag)?;
                let one = |v: &String| v.replace('\\', " ");
                Some(values.iter().map(one).collect::<Vec<_>>().join("\\"))
            };
            match (standard(key.tag), value(key.tag)) {
                (Some(vr), Some(value)) => put(key.tag, vr, value),
                _ => complete &= key.tag == tags::RETRIEVE_AE_TITLE && is_open(&key.value),
            }
        }
        let top = match question.root {
            Root::Patient => Level::Patient,
            Root::Study => Level::Study,
        };
        for level in [Level::Patient, Level::Study, Level::Series, Level::Image] {
            if (top..=self.level).contains(&level) {
                let tag = level.unique_key();
                let value = self.values(tag).unwrap_or_default().join("\\");
                put(tag, standard(tag).unwrap_or(VR::UI), value);
            }
        }
        let text = |fits: fn(char) -> bool| all.iter().all(|a| a.2.chars().all(fits));
        let latin = question.character_set.trim() == "ISO_IR 100";
        let set = match () {
            () if text(|c| c.is_ascii()) => None,
            () if latin && text(|c| c.is_ascii() || ('\u{A0}'..='\u{FF}').contains(&c)) => {
                Some("ISO_IR 100")
            }
            () => Some("ISO_IR 192"),
        };
        let set = set.map(|s| DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, s));
        let elements = all.into_iter().map(|(tag, vr, value)| {
            let value = match (vr, value.parse::<u16>()) {
                (VR::US, Ok(n)) => PrimitiveValue::from(n),
                _ if value.is_empty() => PrimitiveValue::Empty,
                _ => PrimitiveValue::from(value),
            };
            DataElement::new(tag, vr, value)
        });
        Match {
            object: InMemDicomObject::from_element_iter(set.into_iter().chain(elements)),
            complete,
        }
    }
}
