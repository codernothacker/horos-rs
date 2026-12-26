//! `pacs.sqlite`: settings, nodes, rules, the send queue, the origin of
//! objects and the activity log. The library lock keeps other processes out.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use viewer_library::ImageId;

use crate::auto::Earlier;
use crate::error::{Error, Reason, Result};
use crate::model::*;

pub(crate) const FILE_NAME: &str = "pacs.sqlite";
const VERSION: i64 = 2;
/// Settings by the number of a node or rule. What is not there is as usual.
const NODE_OPTIONS: &str = "node-options";
const RULE_EARLIER: &str = "rule-earlier";

/// Times are Unix milliseconds. `job_file.state` is a `FileState`.
const SCHEMA: &str = "
CREATE TABLE setting (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE node (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    host TEXT NOT NULL,
    port INTEGER NOT NULL,
    ae_title TEXT NOT NULL,
    tls TEXT,
    retrieve TEXT NOT NULL,
    for_query INTEGER NOT NULL,
    for_send INTEGER NOT NULL,
    web TEXT
);
CREATE TABLE rule (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    node INTEGER NOT NULL REFERENCES node ON DELETE CASCADE,
    filter TEXT NOT NULL,
    trigger TEXT NOT NULL,
    images_only INTEGER NOT NULL,
    schedule TEXT NOT NULL,
    -- Objects that came before this time are left alone.
    since INTEGER NOT NULL
);
CREATE TABLE job (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    node INTEGER NOT NULL REFERENCES node ON DELETE CASCADE,
    rule INTEGER REFERENCES rule ON DELETE SET NULL,
    created INTEGER NOT NULL,
    not_before INTEGER NOT NULL,
    window_from INTEGER,
    window_to INTEGER
);
CREATE INDEX job_node ON job (node);
CREATE TABLE job_file (
    id INTEGER PRIMARY KEY,
    job INTEGER NOT NULL REFERENCES job ON DELETE CASCADE,
    image INTEGER NOT NULL,
    state INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_try INTEGER NOT NULL DEFAULT 0,
    reason INTEGER,
    changed INTEGER NOT NULL
);
CREATE INDEX job_file_job ON job_file (job, state);
-- What each rule has queued, for ever.
CREATE TABLE routed (
    rule INTEGER NOT NULL REFERENCES rule ON DELETE CASCADE,
    node INTEGER NOT NULL,
    study_uid TEXT NOT NULL,
    sop_uid TEXT NOT NULL,
    PRIMARY KEY (rule, node, study_uid, sop_uid)
) WITHOUT ROWID;
-- Where objects came from. Node 0 is unknown. `pending` until the rules
-- have seen it.
CREATE TABLE arrival (
    study_uid TEXT NOT NULL,
    sop_uid TEXT NOT NULL,
    origin INTEGER NOT NULL,
    node INTEGER NOT NULL,
    time INTEGER NOT NULL,
    pending INTEGER NOT NULL,
    PRIMARY KEY (study_uid, sop_uid, origin, node)
) WITHOUT ROWID;
CREATE INDEX arrival_pending ON arrival (study_uid) WHERE pending;
CREATE TABLE activity (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    time INTEGER NOT NULL,
    until INTEGER NOT NULL,
    node TEXT,
    kind INTEGER NOT NULL,
    ok INTEGER NOT NULL,
    duplicates INTEGER NOT NULL,
    warnings INTEGER NOT NULL,
    failed INTEGER NOT NULL,
    reason INTEGER
);
CREATE INDEX activity_until ON activity (until);
";

/// From the version before to each one after 1.
const CHANGES: [&str; 1] = ["ALTER TABLE node ADD COLUMN web TEXT"];

/// A panic elsewhere rolls its transaction back, so the state is sound.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_millis() as i64)
}

fn json<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| Error::Format)
}

type ById<T> = BTreeMap<i64, T>;

/// Something that is stored under a name, or its default.
fn named<T: DeserializeOwned + Default>(db: &Connection, name: &str) -> Result<T> {
    let text: Option<String> = db
        .query_row("SELECT value FROM setting WHERE name = ?1", [name], |r| {
            r.get(0)
        })
        .optional()?;
    text.map_or_else(|| Ok(T::default()), |t| parse(&t))
}

fn put_named<T: Serialize>(tx: &Transaction, name: &str, value: &T) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO setting (name, value) VALUES (?1, ?2)",
        [name, json(value)?.as_str()],
    )?;
    Ok(())
}

/// Store it for this number, or take it out.
fn put_by_id<T>(tx: &Transaction, name: &str, id: i64, value: Option<&T>) -> Result<()>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned,
{
    let mut all: ById<T> = named(tx, name)?;
    let before = match value {
        Some(value) => all.insert(id, value.clone()),
        None => all.remove(&id),
    };
    if before.as_ref() == value {
        return Ok(());
    }
    put_named(tx, name, &all)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(|_| Error::Format)
}

/// An object that arrived, or is about to.
#[derive(Clone)]
pub(crate) struct Arrival {
    pub study_uid: String,
    pub sop_uid: String,
    pub origin: Origin,
    /// `None` when the sender is not a known node.
    pub node: Option<NodeId>,
    pub time: i64,
}

/// Files of a study for a rule.
pub(crate) struct Objects {
    pub study_uid: String,
    /// SOP Instance UIDs, and their files.
    pub objects: Vec<(String, ImageId)>,
}

pub(crate) struct DueFile {
    pub id: i64,
    pub image: ImageId,
    pub job: JobId,
}

/// What came of an attempt to send a file.
#[derive(Clone, Copy)]
pub(crate) enum Attempt {
    Sent,
    /// Tried again, up to the limit of the policy.
    Later(Reason),
    Failed(Reason),
    Missing,
}

pub(crate) struct Db(Mutex<Connection>);

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.set_prepared_statement_cache_capacity(64);
        let found: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if found > VERSION {
            return Err(Error::NewerVersion {
                found,
                known: VERSION,
            });
        }
        if found == 0 {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.commit()?;
        } else if found < VERSION {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for change in CHANGES.iter().skip(found as usize - 1) {
                tx.execute_batch(change)?;
            }
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.commit()?;
        }
        Ok(Self(Mutex::new(db)))
    }

    /// Run in one transaction, which is undone on an error.
    fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut db = lock(&self.0);
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    // Settings

    pub fn settings(&self) -> Result<Settings> {
        let text: Option<String> = lock(&self.0)
            .query_row("SELECT value FROM setting WHERE name = 'main'", [], |r| {
                r.get(0)
            })
            .optional()?;
        text.map_or_else(|| Ok(Settings::default()), |t| parse(&t))
    }

    pub fn set_settings(&self, settings: &Settings) -> Result<()> {
        let value = json(settings)?;
        self.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO setting (name, value) VALUES ('main', ?1)",
                [value],
            )?;
            Ok(())
        })
    }

    /// Something with a name of its own, or its default.
    pub fn stored<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T> {
        named(&lock(&self.0), name)
    }

    pub fn store<T: Serialize>(&self, name: &str, value: &T) -> Result<()> {
        self.write(|tx| put_named(tx, name, value))
    }

    /// Changes what is stored, or leaves all of it when `change` refuses.
    pub fn change<T>(&self, name: &str, change: impl FnOnce(&mut T) -> Result<()>) -> Result<()>
    where
        T: Serialize + DeserializeOwned + Default,
    {
        self.write(|tx| {
            let mut value: T = named(tx, name)?;
            change(&mut value)?;
            put_named(tx, name, &value)
        })
    }

    /// `YYYYMMDD` of the local day, so many days ago.
    pub fn local_day(&self, ago: u32) -> Result<String> {
        let back = format!("-{ago} days");
        Ok(lock(&self.0).query_row(
            "SELECT strftime('%Y%m%d', 'now', 'localtime', ?1)",
            [back],
            |r| r.get(0),
        )?)
    }

    // Nodes

    pub fn nodes(&self) -> Result<Vec<Node>> {
        let db = lock(&self.0);
        let mut options: ById<NodeOptions> = named(&db, NODE_OPTIONS)?;
        let mut query = db.prepare_cached(
            "SELECT id, name, host, port, ae_title, tls, retrieve, for_query, for_send,
                web
             FROM node ORDER BY name COLLATE NOCASE, id",
        )?;
        let mut rows = query.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let tls: Option<String> = r.get(5)?;
            let web: Option<String> = r.get(9)?;
            let id: NodeId = r.get(0)?;
            out.push(Node {
                id,
                config: NodeConfig {
                    name: r.get(1)?,
                    host: r.get(2)?,
                    port: r.get(3)?,
                    ae_title: r.get(4)?,
                    tls: tls.as_deref().map(parse).transpose()?,
                    retrieve: parse(&r.get::<_, String>(6)?)?,
                    for_query: r.get(7)?,
                    for_send: r.get(8)?,
                    web: web.as_deref().map(parse).transpose()?,
                    options: options.remove(&id.0).unwrap_or_default(),
                },
            });
        }
        Ok(out)
    }

    pub fn node(&self, id: NodeId) -> Result<Node> {
        let mut nodes = self.nodes()?.into_iter();
        nodes.find(|n| n.id == id).ok_or(Error::NotFound("node"))
    }

    /// Insert, or change the node with this id.
    pub fn save_node(&self, id: Option<NodeId>, c: &NodeConfig) -> Result<NodeId> {
        let tls = c.tls.as_ref().map(json).transpose()?;
        let retrieve = json(&c.retrieve)?;
        let web = c.web.as_ref().map(json).transpose()?;
        let options = Some(&c.options).filter(|o| **o != NodeOptions::default());
        self.write(|tx| {
            let taken: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM node WHERE name = ?1 AND id IS NOT ?2)",
                params![c.name, id],
                |r| r.get(0),
            )?;
            if taken {
                return Err(Error::Invalid("another node has this name"));
            }
            let args = params![
                id,
                c.name,
                c.host,
                c.port,
                c.ae_title,
                tls,
                retrieve,
                c.for_query,
                c.for_send,
                web
            ];
            if let Some(id) = id {
                let n = tx.execute(
                    "UPDATE node SET name = ?2, host = ?3, port = ?4, ae_title = ?5, tls = ?6,
                        retrieve = ?7, for_query = ?8, for_send = ?9, web = ?10
                        WHERE id = ?1",
                    args,
                )?;
                if n == 0 {
                    return Err(Error::NotFound("node"));
                }
                put_by_id(tx, NODE_OPTIONS, id.0, options)?;
                return Ok(id);
            }
            tx.execute(
                "INSERT INTO node (id, name, host, port, ae_title, tls, retrieve, for_query,
                    for_send, web) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                args,
            )?;
            let id = tx.last_insert_rowid();
            put_by_id(tx, NODE_OPTIONS, id, options)?;
            Ok(NodeId(id))
        })
    }

    pub fn delete_node(&self, id: NodeId) -> Result<()> {
        self.write(|tx| {
            // Its rules go with it.
            let mut rules = tx.prepare("SELECT id FROM rule WHERE node = ?1")?;
            let rules = rules.query_map([id], |r| r.get::<_, i64>(0))?;
            for rule in rules.collect::<rusqlite::Result<Vec<_>>>()? {
                put_by_id::<Earlier>(tx, RULE_EARLIER, rule, None)?;
            }
            put_by_id::<NodeOptions>(tx, NODE_OPTIONS, id.0, None)?;
            match tx.execute("DELETE FROM node WHERE id = ?1", [id])? {
                0 => Err(Error::NotFound("node")),
                _ => Ok(()),
            }
        })
    }

    // Rules

    pub fn rules(&self) -> Result<Vec<Rule>> {
        let rules = self.rules_since()?;
        rules.into_iter().map(|r| r.map(|(rule, _)| rule)).collect()
    }

    /// With the time from which they apply. A rule that this version cannot
    /// read does not hide the others.
    pub fn rules_since(&self) -> Result<Vec<Result<(Rule, i64)>>> {
        let db = lock(&self.0);
        let earlier: ById<Earlier> = named(&db, RULE_EARLIER)?;
        let mut query = db.prepare_cached(
            "SELECT id, name, enabled, node, filter, trigger, images_only, schedule, since
             FROM rule ORDER BY id",
        )?;
        let mut rows = query.query([])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            out.push(rule(r, &earlier));
        }
        Ok(out)
    }

    pub fn save_rule(&self, id: Option<RuleId>, c: &RuleConfig) -> Result<RuleId> {
        c.schedule.check()?;
        let old = match id {
            None => None,
            Some(id) => {
                let rules = self.rules_since()?.into_iter().flatten();
                rules.into_iter().find(|(r, _)| r.id == id)
            }
        };
        // Only a new name or schedule leaves the start as it is.
        let since = match old {
            Some((r, since))
                if (r.config.enabled, r.config.node, r.config.trigger)
                    == (c.enabled, c.node, c.trigger)
                    && (&r.config.filter, r.config.images_only) == (&c.filter, c.images_only) =>
            {
                since
            }
            _ => now(),
        };
        let (filter, trigger) = (json(&c.filter)?, json(&c.trigger)?);
        let schedule = json(&c.schedule)?;
        self.write(|tx| {
            let node: Option<bool> = tx
                .query_row("SELECT for_send FROM node WHERE id = ?1", [c.node], |r| {
                    r.get(0)
                })
                .optional()?;
            match node {
                None => return Err(Error::NotFound("node")),
                Some(false) => return Err(Error::Invalid("nothing is sent to this node")),
                Some(true) => {}
            }
            let args = params![
                id,
                c.name,
                c.enabled,
                c.node,
                filter,
                trigger,
                c.images_only,
                schedule,
                since
            ];
            if let Some(id) = id {
                let n = tx.execute(
                    "UPDATE rule SET name = ?2, enabled = ?3, node = ?4, filter = ?5,
                        trigger = ?6, images_only = ?7, schedule = ?8, since = ?9 WHERE id = ?1",
                    args,
                )?;
                if n == 0 {
                    return Err(Error::NotFound("rule"));
                }
                put_by_id(tx, RULE_EARLIER, id.0, c.earlier.as_ref())?;
                return Ok(id);
            }
            tx.execute(
                "INSERT INTO rule (id, name, enabled, node, filter, trigger, images_only, schedule,
                    since) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                args,
            )?;
            let id = tx.last_insert_rowid();
            put_by_id(tx, RULE_EARLIER, id, c.earlier.as_ref())?;
            Ok(RuleId(id))
        })
    }

    pub fn delete_rule(&self, id: RuleId) -> Result<()> {
        self.write(|tx| {
            put_by_id::<Earlier>(tx, RULE_EARLIER, id.0, None)?;
            match tx.execute("DELETE FROM rule WHERE id = ?1", [id])? {
                0 => Err(Error::NotFound("rule")),
                _ => Ok(()),
            }
        })
    }

    // Arrivals

    /// Note where objects come from. Those that are new to the table are
    /// returned as `true`.
    pub fn add_arrivals(&self, arrivals: &[Arrival]) -> Result<Vec<bool>> {
        self.write(|tx| {
            let mut known = tx.prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM arrival WHERE study_uid = ?1 AND sop_uid = ?2
                    AND origin = ?3 AND node = ?4)",
            )?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO arrival (study_uid, sop_uid, origin, node, time, pending)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1)
                 ON CONFLICT DO UPDATE SET time = ?5, pending = 1",
            )?;
            let mut new = Vec::with_capacity(arrivals.len());
            for a in arrivals {
                let origin = a.origin as i64;
                let node = a.node.map_or(0, |n| n.0);
                let known: bool =
                    known.query_row(params![a.study_uid, a.sop_uid, origin, node], |r| r.get(0))?;
                insert.execute(params![a.study_uid, a.sop_uid, origin, node, a.time])?;
                new.push(!known);
            }
            Ok(new)
        })
    }

    pub fn remove_arrival(&self, a: &Arrival) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "DELETE FROM arrival WHERE study_uid = ?1 AND sop_uid = ?2 AND origin = ?3
                    AND node = ?4",
                params![
                    a.study_uid,
                    a.sop_uid,
                    a.origin as i64,
                    a.node.map_or(0, |n| n.0)
                ],
            )?;
            Ok(())
        })
    }

    pub fn arrivals(&self, study_uid: &str) -> Result<Vec<Arrival>> {
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT sop_uid, origin, node, time FROM arrival WHERE study_uid = ?1",
        )?;
        let rows = query.query_map([study_uid], |r| {
            let node: i64 = r.get(2)?;
            Ok(Arrival {
                study_uid: study_uid.to_owned(),
                sop_uid: r.get(0)?,
                origin: if r.get::<_, i64>(1)? == Origin::Received as i64 {
                    Origin::Received
                } else {
                    Origin::Imported
                },
                node: (node != 0).then_some(NodeId(node)),
                time: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One pending object for each study.
    pub fn pending_studies(&self) -> Result<Vec<(String, String)>> {
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT study_uid, min(sop_uid) FROM arrival WHERE pending GROUP BY study_uid",
        )?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The rules have seen these objects.
    pub fn arrivals_done(&self, arrivals: &[&Arrival]) -> Result<()> {
        self.write(|tx| {
            // Not when it has arrived again since.
            let mut update = tx.prepare_cached(
                "UPDATE arrival SET pending = 0 WHERE pending AND study_uid = ?1 AND sop_uid = ?2
                    AND origin = ?3 AND node = ?4 AND time <= ?5",
            )?;
            for a in arrivals {
                let node = a.node.map_or(0, |n| n.0);
                update.execute(params![
                    a.study_uid,
                    a.sop_uid,
                    a.origin as i64,
                    node,
                    a.time
                ])?;
            }
            Ok(())
        })
    }

    // Queue

    /// Queue what this rule has not queued yet, or everything if `again`. A job for each
    /// study, or none: with their number of files.
    pub fn route(
        &self,
        rule: &Rule,
        studies: &[Objects],
        again: bool,
    ) -> Result<Vec<Option<(JobId, u32)>>> {
        self.write(|tx| {
            let mut insert =
                tx.prepare_cached("INSERT OR IGNORE INTO routed VALUES (?1, ?2, ?3, ?4)")?;
            let mut jobs = Vec::with_capacity(studies.len());
            for study in studies {
                let mut images = Vec::new();
                for (sop_uid, image) in &study.objects {
                    let args = params![rule.id, rule.config.node, study.study_uid, sop_uid];
                    if insert.execute(args)? > 0 || again {
                        images.push(*image);
                    }
                }
                if images.is_empty() {
                    jobs.push(None);
                    continue;
                }
                let schedule = rule.config.schedule;
                let job = add_job(tx, rule.config.node, Some(rule.id), schedule, &images)?;
                jobs.push(Some((job, images.len() as u32)));
            }
            Ok(jobs)
        })
    }

    /// Whether this rule has queued all of them before.
    pub fn is_routed(&self, rule: &Rule, study: &Objects) -> Result<bool> {
        let db = lock(&self.0);
        let mut known = db.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM routed WHERE rule = ?1 AND node = ?2
                AND study_uid = ?3 AND sop_uid = ?4)",
        )?;
        for (sop_uid, _) in &study.objects {
            let args = params![rule.id, rule.config.node, study.study_uid, sop_uid];
            if !known.query_row(args, |r| r.get::<_, bool>(0))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn add_job(&self, node: NodeId, schedule: Schedule, images: &[ImageId]) -> Result<JobId> {
        schedule.check()?;
        self.write(|tx| add_job(tx, node, None, schedule, images))
    }

    pub fn jobs(&self) -> Result<Vec<SendJob>> {
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT j.id, j.node, j.rule, j.created,
                sum(f.state = 0), sum(f.state = 1), sum(f.state = 2), sum(f.state = 3),
                sum(f.state = 4),
                max(j.not_before, min(CASE WHEN f.state = 0 THEN f.next_try END)),
                (SELECT reason FROM job_file p WHERE p.job = j.id AND p.reason IS NOT NULL
                 ORDER BY p.changed DESC, p.id DESC LIMIT 1)
             FROM job j JOIN job_file f ON f.job = j.id GROUP BY j.id ORDER BY j.id DESC",
        )?;
        let rows = query.query_map([], |r| {
            let next: Option<i64> = r.get(9)?;
            let reason: Option<i64> = r.get(10)?;
            Ok(SendJob {
                id: r.get(0)?,
                node: r.get(1)?,
                rule: r.get(2)?,
                created: r.get::<_, i64>(3)? / 1000,
                counts: JobCounts {
                    waiting: r.get(4)?,
                    sent: r.get(5)?,
                    failed: r.get(6)?,
                    missing: r.get(7)?,
                    cancelled: r.get(8)?,
                },
                next_attempt: next.map(|t| t / 1000),
                problem: reason.map(Reason::from_code),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn job_files(&self, job: JobId) -> Result<Vec<SendFile>> {
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT image, state, attempts, reason FROM job_file WHERE job = ?1 ORDER BY id",
        )?;
        let rows = query.query_map([job], |r| {
            let reason: Option<i64> = r.get(3)?;
            Ok(SendFile {
                image: r.get(0)?,
                state: FileState::from_code(r.get(1)?),
                attempts: r.get(2)?,
                problem: reason.map(Reason::from_code),
            })
        })?;
        let files: Vec<_> = rows.collect::<rusqlite::Result<_>>()?;
        if files.is_empty() {
            return Err(Error::NotFound("send job"));
        }
        Ok(files)
    }

    /// Files that were not sent wait again, with new attempts.
    pub fn retry_job(&self, job: JobId) -> Result<()> {
        self.write(|tx| {
            expect_job(tx, job)?;
            tx.execute(
                "UPDATE job_file SET state = 0, attempts = 0, next_try = 0, changed = ?2
                 WHERE job = ?1 AND state <> 1",
                params![job, now()],
            )?;
            // The user wants it now.
            tx.execute(
                "UPDATE job SET not_before = 0, window_from = NULL, window_to = NULL
                 WHERE id = ?1",
                [job],
            )?;
            Ok(())
        })
    }

    pub fn cancel_job(&self, job: JobId) -> Result<()> {
        self.write(|tx| {
            expect_job(tx, job)?;
            tx.execute(
                "UPDATE job_file SET state = 4, reason = ?2, changed = ?3
                 WHERE job = ?1 AND state = 0",
                params![job, Reason::Cancelled.code(), now()],
            )?;
            Ok(())
        })
    }

    pub fn clear_finished_jobs(&self) -> Result<()> {
        self.write(|tx| delete_finished_jobs(tx, i64::MAX))
    }

    /// Nodes with files that can be sent now, and when others become due.
    pub fn due_nodes(&self) -> Result<(Vec<NodeId>, Option<i64>)> {
        let (now, minute) = (now(), self.local_minute()?);
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT j.node, j.window_from, j.window_to,
                max(j.not_before, min(f.next_try))
             FROM job j JOIN job_file f ON f.job = j.id AND f.state = 0 GROUP BY j.id",
        )?;
        let mut rows = query.query([])?;
        let (mut nodes, mut next) = (Vec::new(), None::<i64>);
        while let Some(r) = rows.next()? {
            let due: i64 = r.get(3)?;
            if !in_window(r.get(1)?, r.get(2)?, minute) {
                // Looked at again every minute, as clocks are changed.
                next = Some(next.unwrap_or(i64::MAX).min(now + 60_000));
            } else if due > now {
                next = Some(next.unwrap_or(i64::MAX).min(due));
            } else {
                let node = r.get(0)?;
                if !nodes.contains(&node) {
                    nodes.push(node);
                }
            }
        }
        Ok((nodes, next))
    }

    /// Files for one association, those with failures last.
    pub fn due_files(&self, node: NodeId, limit: u32) -> Result<Vec<DueFile>> {
        let minute = self.local_minute()?;
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT f.id, f.image, f.job FROM job j JOIN job_file f ON f.job = j.id
             WHERE j.node = ?1 AND f.state = 0 AND f.next_try <= ?2 AND j.not_before <= ?2
                AND CASE WHEN j.window_from IS NULL THEN 1
                    WHEN j.window_from < j.window_to
                        THEN ?3 >= j.window_from AND ?3 < j.window_to
                    ELSE ?3 >= j.window_from OR ?3 < j.window_to END
             ORDER BY f.attempts, f.id LIMIT ?4",
        )?;
        let rows = query.query_map(params![node, now(), minute, limit], |r| {
            Ok(DueFile {
                id: r.get(0)?,
                image: r.get(1)?,
                job: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn finish_file(&self, file: i64, attempt: Attempt, policy: &RetryPolicy) -> Result<()> {
        self.write(|tx| finish(tx, &[file], attempt, policy).map(drop))
    }

    /// The node cannot be reached, or refuses us: this concerns every file
    /// that is due, not only those of the last association. Gives the number
    /// of files that have now failed.
    pub fn finish_node(&self, node: NodeId, reason: Reason, policy: &RetryPolicy) -> Result<u32> {
        let files = self.due_files(node, u32::MAX)?;
        let files: Vec<i64> = files.iter().map(|f| f.id).collect();
        let attempt = if reason.is_temporary() {
            Attempt::Later(reason)
        } else {
            Attempt::Failed(reason)
        };
        self.write(|tx| finish(tx, &files, attempt, policy))
    }

    fn local_minute(&self) -> Result<u16> {
        Ok(lock(&self.0)
            .prepare_cached(
                "SELECT strftime('%H', 'now', 'localtime') * 60
                    + strftime('%M', 'now', 'localtime')",
            )?
            .query_row([], |r| r.get(0))?)
    }

    // Activity

    /// Add a line, or for objects received or sent in a row, add to the last.
    pub fn log(
        &self,
        node: Option<&str>,
        kind: ActivityKind,
        counts: ActivityCounts,
        reason: Option<Reason>,
    ) -> Result<()> {
        let now = now();
        let reason = reason.map(Reason::code);
        let joined = matches!(
            kind,
            ActivityKind::Receive
                | ActivityKind::Conflict
                | ActivityKind::Send
                | ActivityKind::Answer
                | ActivityKind::Deliver
        );
        self.write(|tx| {
            let c = counts;
            let args = params![
                now,
                node,
                kind.code(),
                c.ok,
                c.duplicates,
                c.warnings,
                c.failed,
                reason
            ];
            if joined {
                let n = tx
                    .prepare_cached(
                        "UPDATE activity SET until = ?1, ok = ok + ?4,
                            duplicates = duplicates + ?5, warnings = warnings + ?6,
                            failed = failed + ?7
                         WHERE id = (SELECT max(id) FROM activity WHERE until >= ?1 - 60000
                            AND node IS ?2 AND kind = ?3 AND reason IS ?8)",
                    )?
                    .execute(args)?;
                if n > 0 {
                    return Ok(());
                }
            }
            tx.prepare_cached(
                "INSERT INTO activity (time, until, node, kind, ok, duplicates, warnings, failed,
                    reason) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(args)?;
            Ok(())
        })
    }

    pub fn activity(&self, limit: u32) -> Result<Vec<Activity>> {
        let db = lock(&self.0);
        let mut query = db.prepare_cached(
            "SELECT id, time, until, node, kind, ok, duplicates, warnings, failed, reason
             FROM activity ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = query.query_map([limit], |r| {
            let reason: Option<i64> = r.get(9)?;
            let reason = reason.map(Reason::from_code);
            let counts = ActivityCounts {
                ok: r.get(5)?,
                duplicates: r.get(6)?,
                warnings: r.get(7)?,
                failed: r.get(8)?,
            };
            let kind = ActivityKind::from_code(r.get(4)?);
            Ok(kind.map(|kind| Activity {
                id: r.get(0).unwrap_or_default(),
                time: r.get::<_, i64>(1).unwrap_or_default() / 1000,
                until: r.get::<_, i64>(2).unwrap_or_default() / 1000,
                node: r.get(3).unwrap_or_default(),
                kind,
                counts,
                result: match (reason, counts.ok, counts.failed) {
                    (Some(Reason::Cancelled), ..) => ActivityResult::Cancelled,
                    (_, _, 0) => ActivityResult::Success,
                    (_, 0, _) => ActivityResult::Failed,
                    _ => ActivityResult::Partial,
                },
                reason,
            }))
        })?;
        let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows.into_iter().flatten().collect())
    }

    pub fn clean_up(&self, days: u32) -> Result<()> {
        let before = now() - i64::from(days) * 86_400_000;
        self.write(|tx| {
            tx.execute("DELETE FROM activity WHERE until < ?1", [before])?;
            delete_finished_jobs(tx, before)
        })
    }
}

fn rule(r: &Row, earlier: &ById<Earlier>) -> Result<(Rule, i64)> {
    let text = |i| r.get::<_, String>(i);
    let id: RuleId = r.get(0)?;
    let config = RuleConfig {
        name: r.get(1)?,
        enabled: r.get(2)?,
        node: r.get(3)?,
        filter: parse(&text(4)?)?,
        trigger: parse(&text(5)?)?,
        images_only: r.get(6)?,
        schedule: parse(&text(7)?)?,
        earlier: earlier.get(&id.0).copied(),
    };
    Ok((Rule { id, config }, r.get(8)?))
}

fn expect_job(tx: &Transaction, job: JobId) -> Result<()> {
    let known: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM job WHERE id = ?1)",
        [job],
        |r| r.get(0),
    )?;
    known.then_some(()).ok_or(Error::NotFound("send job"))
}

fn add_job(
    tx: &Transaction,
    node: NodeId,
    rule: Option<RuleId>,
    schedule: Schedule,
    images: &[ImageId],
) -> Result<JobId> {
    let now = now();
    let (not_before, window) = match schedule {
        Schedule::Now => (now, None),
        Schedule::After(d) => {
            let delay = i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
            (now.saturating_add(delay), None)
        }
        Schedule::Daily(w) => (now, Some(w)),
    };
    tx.execute(
        "INSERT INTO job (node, rule, created, not_before, window_from, window_to)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            node,
            rule,
            now,
            not_before,
            window.map(|w| w.from),
            window.map(|w| w.to)
        ],
    )?;
    let job = JobId(tx.last_insert_rowid());
    let mut insert =
        tx.prepare_cached("INSERT INTO job_file (job, image, changed) VALUES (?1, ?2, ?3)")?;
    for image in images {
        insert.execute(params![job, image, now])?;
    }
    Ok(job)
}

fn delete_finished_jobs(tx: &Transaction, before: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM job WHERE NOT EXISTS (SELECT 1 FROM job_file f WHERE f.job = job.id
            AND (f.state = 0 OR f.changed >= ?1))",
        [before],
    )?;
    Ok(())
}

/// Gives the number of files that will not be tried again.
fn finish(tx: &Transaction, files: &[i64], attempt: Attempt, policy: &RetryPolicy) -> Result<u32> {
    let now = now();
    let mut get = tx.prepare_cached("SELECT attempts FROM job_file WHERE id = ?1")?;
    // A file that was cancelled while the node took it was sent all the same.
    let mut set = tx.prepare_cached(
        "UPDATE job_file SET state = ?2, attempts = ?3, next_try = ?4, reason = ?5, changed = ?6
         WHERE id = ?1 AND (state = 0 OR ?2 = 1)",
    )?;
    let mut failed = 0;
    for id in files {
        // Deleted with its node or job.
        let Some(old) = get.query_row([id], |r| r.get::<_, u32>(0)).optional()? else {
            continue;
        };
        let attempts = old.saturating_add(1);
        let delay = i64::try_from(policy.delay(attempts).as_millis()).unwrap_or(i64::MAX);
        let (state, next, reason) = match attempt {
            Attempt::Sent => (1, 0, None),
            Attempt::Later(r) if attempts < policy.max_attempts => {
                (0, now.saturating_add(delay), Some(r))
            }
            Attempt::Later(r) | Attempt::Failed(r) => (2, 0, Some(r)),
            Attempt::Missing => (3, 0, Some(Reason::Missing)),
        };
        failed += u32::from(state != 0 && state != 1);
        set.execute(params![
            id,
            state,
            attempts,
            next,
            reason.map(Reason::code),
            now
        ])?;
    }
    Ok(failed)
}

fn in_window(from: Option<u16>, to: Option<u16>, minute: u16) -> bool {
    match (from, to) {
        (Some(from), Some(to)) if from < to => (from..to).contains(&minute),
        (Some(from), Some(to)) => minute >= from || minute < to,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows() {
        let (day, night) = ((Some(480), Some(1020)), (Some(1320), Some(360)));
        for (minute, in_day, in_night) in [
            (0, false, true),
            (359, false, true),
            (360, false, false),
            (479, false, false),
            (480, true, false),
            (1019, true, false),
            (1020, false, false),
            (1320, false, true),
        ] {
            assert_eq!(in_window(day.0, day.1, minute), in_day, "{minute}");
            assert_eq!(in_window(night.0, night.1, minute), in_night, "{minute}");
        }
        assert!(in_window(None, None, 0));
    }

    #[test]
    fn delays_grow_to_a_limit() {
        let policy = RetryPolicy {
            first_delay: std::time::Duration::from_secs(10),
            max_delay: std::time::Duration::from_secs(60),
            max_attempts: 9,
        };
        let delays: Vec<_> = [1, 2, 3, 4, 5, 1000]
            .iter()
            .map(|n| policy.delay(*n).as_secs())
            .collect();
        assert_eq!(delays, [10, 20, 40, 60, 60, 60]);
    }

    #[test]
    fn a_newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        Db::open(&path).unwrap();
        let raw = Connection::open(&path).unwrap();
        raw.pragma_update(None, "user_version", VERSION + 1)
            .unwrap();
        drop(raw);
        assert!(matches!(
            Db::open(&path),
            Err(Error::NewerVersion { found: 3, known: 2 })
        ));
    }

    #[test]
    fn reasons_and_kinds_survive_the_database() {
        for code in 0..=45 {
            assert_eq!(Reason::from_code(code).code(), code);
        }
        for r in [Reason::Answer(0xA700), Reason::Answer(0)] {
            assert_eq!(Reason::from_code(r.code()), r);
        }
        assert_eq!(Reason::from_code(-5), Reason::Internal);
        assert_eq!(ActivityKind::from_code(6), Some(ActivityKind::Test));
        assert_eq!(ActivityKind::from_code(8), Some(ActivityKind::Deliver));
        assert_eq!(ActivityKind::from_code(9), None);
    }
}
