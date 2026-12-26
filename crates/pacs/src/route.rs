//! Routing rules.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;
use viewer_library::{StoredFile, StudyFilter, StudyId, StudyQuery, StudyRow};

use crate::auto::{is_earlier, is_like};
use crate::db::{Arrival, Objects, lock};
use crate::error::{Error, Result};
use crate::model::*;
use crate::patient::PatientKey;
use crate::service::Shared;

/// Objects usually come in a row. They are looked at together.
const GATHER: Duration = Duration::from_millis(500);
/// After a failure of a database.
const AGAIN: Duration = Duration::from_secs(30);

pub(crate) async fn run(shared: Arc<Shared>) {
    let work = {
        let shared = shared.clone();
        move || {
            if let Err(e) = shared.find_pending() {
                tracing::error!("could not read what is left to route: {e}");
            }
        }
    };
    let _ = spawn_blocking(work).await;
    loop {
        if lock(&shared.changed).is_empty() {
            tokio::select! {
                () = shared.stop.cancelled() => return,
                () = shared.route.notified() => {}
            }
        }
        tokio::select! {
            () = shared.stop.cancelled() => return,
            () = tokio::time::sleep(GATHER) => {}
        }
        let studies = std::mem::take(&mut *lock(&shared.changed));
        let worker = shared.clone();
        let failed = spawn_blocking(move || {
            let mut failed = Vec::new();
            for study in studies {
                if let Err(e) = worker.route_study(study) {
                    tracing::error!("could not apply the routing rules: {e}");
                    failed.push(study);
                }
            }
            failed
        })
        .await
        .unwrap_or_default();
        if !failed.is_empty() {
            tokio::select! {
                () = shared.stop.cancelled() => return,
                () = tokio::time::sleep(AGAIN) => {}
            }
            lock(&shared.changed).extend(failed);
        }
    }
}

/// A study for the rules, without what is merged into it.
struct ToRoute {
    study: StudyRow,
    study_uid: String,
    files: Vec<StoredFile>,
    arrivals: Vec<Arrival>,
}

impl ToRoute {
    /// What the rule sends of it, and how many it does not because they came from its node.
    /// Only what arrived as `wanted`, or everything.
    fn objects(
        &self,
        rule: &RuleConfig,
        wanted: Option<&dyn Fn(&Arrival) -> bool>,
    ) -> (Objects, u32) {
        let mut arrived: HashMap<&str, Vec<_>> = HashMap::new();
        for a in &self.arrivals {
            arrived.entry(&a.sop_uid).or_default().push(a);
        }
        let (mut objects, mut from_there) = (Vec::new(), 0);
        for file in &self.files {
            let Some(uid) = file.sop_instance_uid.as_deref() else {
                continue;
            };
            let arrived = arrived.get(uid).map(Vec::as_slice).unwrap_or_default();
            if (rule.images_only && !file.has_pixels)
                || wanted.is_some_and(|wanted| !arrived.iter().any(|a| wanted(a)))
            {
                continue;
            }
            if arrived.iter().any(|a| a.node == Some(rule.node)) {
                from_there += 1;
                continue;
            }
            objects.push((uid.to_owned(), file.image));
        }
        let study_uid = self.study_uid.clone();
        (Objects { study_uid, objects }, from_there)
    }
}

impl Shared {
    /// What arrived before the program ended, and is in the library.
    /// Anything else is still in the incoming folder, and reported with
    /// [`crate::PacsService::note_imported`].
    fn find_pending(&self) -> Result<()> {
        for (_, sop_uid) in self.db.pending_studies()? {
            for file in self.library.files_by_sop_instance_uid(&sop_uid)? {
                self.route_soon(file.study);
            }
        }
        Ok(())
    }

    fn route_study(&self, id: StudyId) -> Result<()> {
        let _held = self.library.hold_files();
        let Some(arrived) = self.study_to_route(id)? else {
            return Ok(());
        };
        let nodes = self.db.nodes()?;
        for rule in self.db.rules_since()? {
            let (rule, since) = match rule {
                Ok(rule) => rule,
                Err(e) => {
                    tracing::warn!("a routing rule is left out: {e}");
                    continue;
                }
            };
            let to = nodes.iter().find(|n| n.id == rule.config.node);
            let Some(to) = to.filter(|n| rule.config.enabled && n.config.for_send) else {
                continue;
            };
            let wanted = |a: &Arrival| {
                let origin = match rule.config.trigger {
                    Trigger::Received => a.origin == Origin::Received,
                    Trigger::Imported => a.origin == Origin::Imported,
                    Trigger::Both => true,
                };
                origin && a.time >= since
            };
            let (objects, _) = arrived.objects(&rule.config, Some(&wanted));
            if objects.objects.is_empty()
                || !self.matches(&rule.config.filter, &arrived.study)?
                || self.db.is_routed(&rule, &objects)?
            {
                continue;
            }
            let mut studies = vec![objects];
            for study in self.earlier(&rule.config, &arrived.study)? {
                studies.push(study.objects(&rule.config, None).0);
            }
            self.queue(&rule, &to.config.name, &studies, false)?;
        }
        // Objects of another patient under the same UID stay pending.
        let files = arrived.files.iter();
        let present: HashSet<&str> = files
            .filter_map(|f| f.sop_instance_uid.as_deref())
            .collect();
        let done = (arrived.arrivals.iter()).filter(|a| present.contains(a.sop_uid.as_str()));
        self.db.arrivals_done(&done.collect::<Vec<_>>())
    }

    /// A rule for studies that the user has chosen, whether it is switched on or not, when they
    /// came, and whether it has sent them before. What came from its node does not go back.
    pub fn apply_rule(&self, rule: RuleId, studies: &[StudyId]) -> Result<Applied> {
        let _held = self.library.hold_files();
        let rules = self.db.rules()?.into_iter();
        let rule = { rules }
            .find(|r| r.id == rule)
            .ok_or(Error::NotFound("rule"))?;
        let to = self.db.node(rule.config.node)?;
        if !to.config.for_send {
            return Err(Error::Invalid("nothing is sent to this node"));
        }
        let mut applied = Applied::default();
        let (mut all, mut seen) = (Vec::new(), HashSet::new());
        let mut before = Vec::new();
        for study in studies {
            let parts = match self.library.files_by_study(*study) {
                Err(viewer_library::Error::NotFound(_)) => continue,
                parts => parts?,
            };
            // Each as what it is, also when it is shown with others.
            for (part, _) in parts {
                let Some(chosen) = self.study_to_route(part)?.filter(|_| seen.insert(part)) else {
                    continue;
                };
                if !self.matches(&rule.config.filter, &chosen.study)? {
                    applied.others += 1;
                    continue;
                }
                let (objects, from_there) = chosen.objects(&rule.config, None);
                applied.from_there += from_there;
                if !objects.objects.is_empty() {
                    before.extend(self.earlier(&rule.config, &chosen.study)?);
                    all.push(objects);
                }
            }
        }
        for study in before {
            let (objects, _) = study.objects(&rule.config, None);
            if !objects.objects.is_empty() && seen.insert(study.study.id) {
                applied.earlier += 1;
                all.push(objects);
            }
        }
        for (job, files) in self.queue(&rule, &to.config.name, &all, true)? {
            applied.jobs.push(job);
            applied.files += files;
        }
        Ok(applied)
    }

    fn queue(
        &self,
        rule: &Rule,
        node: &str,
        studies: &[Objects],
        again: bool,
    ) -> Result<Vec<(JobId, u32)>> {
        let jobs = self.db.route(rule, studies, again)?;
        let jobs: Vec<_> = jobs.into_iter().flatten().collect();
        let counts = ActivityCounts {
            ok: jobs.iter().map(|j| j.1).sum(),
            ..Default::default()
        };
        if counts.ok > 0 {
            self.log(Some(node), ActivityKind::Route, counts, None);
            for (job, _) in &jobs {
                self.emit(Event::Job(*job));
            }
            self.send.notify_one();
        }
        Ok(jobs)
    }

    /// Earlier studies of the same patient, latest first. Only those that surely are, as nobody
    /// looks at it.
    fn earlier(&self, rule: &RuleConfig, study: &StudyRow) -> Result<Vec<ToRoute>> {
        let who = PatientKey::from(study);
        let Some(wanted) = rule.earlier.filter(|e| e.count > 0 && who.can_be_found()) else {
            return Ok(Vec::new());
        };
        let mut found: Vec<StudyRow> = Vec::new();
        for shown in self.library.studies_of_patient(study.id)? {
            for (part, _) in self.library.files_by_study(shown.id)? {
                let row = self.library.separate_study(part)?;
                found.extend(row.filter(|row| {
                    row.id != study.id
                        && who.is_same(&PatientKey::from(row))
                        && is_earlier(row, study)
                        && is_like(row, study, wanted)
                }));
            }
        }
        found.sort_by(|a, b| {
            let when = |s: &StudyRow| (s.study_date.clone(), s.study_time.clone(), s.id);
            when(b).cmp(&when(a))
        });
        found.dedup_by_key(|s| s.id);
        found.truncate(wanted.count as usize);
        let all = found.iter().map(|s| self.study_to_route(s.id));
        Ok(all
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect())
    }

    /// `None` when it is not there any more.
    fn study_to_route(&self, id: StudyId) -> Result<Option<ToRoute>> {
        let Some(study) = self.library.separate_study(id)? else {
            return Ok(None);
        };
        let files = match self.library.study_files(id) {
            Err(viewer_library::Error::NotFound(_)) => return Ok(None),
            files => files?,
        };
        let study_uid = study.study_instance_uid.clone().unwrap_or_default();
        Ok(Some(ToRoute {
            arrivals: self.db.arrivals(&study_uid)?,
            // Those of studies that are merged into it arrive under their own.
            files: files.into_iter().filter(|f| f.study == id).collect(),
            study_uid,
            study,
        }))
    }

    /// Whether the study is among those that the library finds.
    ///
    /// The library cannot be asked about a single study. Adding words that
    /// this study certainly has keeps the answer the same and the list short.
    fn matches(&self, filter: &StudyFilter, study: &StudyRow) -> Result<bool> {
        let finds = |filter: StudyFilter| -> Result<bool> {
            let query = StudyQuery {
                filter,
                separate: true,
                ..Default::default()
            };
            let page = self.library.studies(&query)?;
            Ok(page.rows.iter().any(|r| r.id == study.id))
        };
        let own = format!("{} {}", study.patient_id, study.patient_name);
        let narrow = StudyFilter {
            text: own.clone(),
            ..Default::default()
        };
        if finds(narrow)? {
            finds(StudyFilter {
                text: format!("{} {own}", filter.text),
                ..filter.clone()
            })
        } else {
            finds(filter.clone())
        }
    }
}
