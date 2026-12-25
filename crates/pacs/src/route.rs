//! Routing rules.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;
use viewer_library::{ImageId, StudyFilter, StudyId, StudyQuery, StudyRow};

use crate::db::lock;
use crate::error::Result;
use crate::model::*;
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
        let Some(study) = self.library.study(id)? else {
            return Ok(());
        };
        let study_uid = study.study_instance_uid.clone().unwrap_or_default();
        let arrivals = self.db.arrivals(&study_uid)?;
        let files = match self.library.study_files(id) {
            Err(viewer_library::Error::NotFound(_)) => return Ok(()),
            files => files?,
        };
        // Those of studies that are merged into it arrive under their own.
        let files: Vec<_> = files.into_iter().filter(|f| f.study == id).collect();
        let present: HashSet<&str> = files
            .iter()
            .filter_map(|f| f.sop_instance_uid.as_deref())
            .collect();
        let mut arrived: HashMap<&str, Vec<_>> = HashMap::new();
        for a in &arrivals {
            arrived.entry(&a.sop_uid).or_default().push(a);
        }
        let nodes = self.db.nodes()?;
        let mut with_pixels = None;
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
            let wanted = |origin| match rule.config.trigger {
                Trigger::Received => origin == Origin::Received,
                Trigger::Imported => origin == Origin::Imported,
                Trigger::Both => true,
            };
            let mut objects: Vec<(&str, ImageId)> = Vec::new();
            for file in &files {
                let Some(uid) = file.sop_instance_uid.as_deref() else {
                    continue;
                };
                let arrived = arrived.get(uid).map(Vec::as_slice).unwrap_or_default();
                if arrived.iter().any(|a| wanted(a.origin) && a.time >= since)
                    && arrived.iter().all(|a| a.node != Some(to.id))
                {
                    objects.push((uid, file.image));
                }
            }
            if objects.is_empty() || !self.matches(&rule.config.filter, &study)? {
                continue;
            }
            if rule.config.images_only {
                let images = match &with_pixels {
                    Some(images) => images,
                    None => with_pixels.insert(self.images_with_pixels(id)?),
                };
                objects.retain(|(_, image)| images.contains(image));
            }
            if let Some((job, count)) = self.db.route(&rule, &study_uid, &objects)? {
                let counts = ActivityCounts {
                    ok: count,
                    ..Default::default()
                };
                self.log(Some(&to.config.name), ActivityKind::Route, counts, None);
                self.emit(Event::Job(job));
                self.send.notify_one();
            }
        }
        // Objects of another patient under the same UID stay pending.
        let done = arrivals
            .iter()
            .filter(|a| present.contains(a.sop_uid.as_str()));
        self.db.arrivals_done(&done.collect::<Vec<_>>())
    }

    fn images_with_pixels(&self, study: StudyId) -> Result<HashSet<ImageId>> {
        let mut out = HashSet::new();
        for series in self.library.series(study)? {
            let frames = self.library.frame_entries(series.id)?;
            out.extend(frames.into_iter().map(|f| f.image));
        }
        Ok(out)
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
